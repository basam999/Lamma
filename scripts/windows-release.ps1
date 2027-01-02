#Requires -Version 7.0
# Run from a trusted checkout. The default runs all stages locally without publishing.
param(
    [string]$Notes,
    [string]$ArabicNotes,
    [ValidateSet('All', 'Build', 'Sign', 'Verify')][string]$Stage = 'All'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

function Build-Installer {
    # Keep local paths out of Rust diagnostics embedded in distributed binaries.
    # Native C dependencies also embed source paths, outside rustc's control.
    # Keep the release cache outside the user's profile, in the ignored target folder.
    $cargoHome = Join-Path $PWD 'src-tauri/target/release-cargo'
    if ($cargoHome.StartsWith($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Use a checkout outside the Windows profile when building public releases.'
    }
    $env:CARGO_HOME = $cargoHome
    $flags = @(
        "--remap-path-prefix=$env:USERPROFILE=/user"
        "--remap-path-prefix=$cargoHome=/cargo"
        "--remap-path-prefix=$PWD=/lamma"
    )
    $env:CARGO_ENCODED_RUSTFLAGS = (@($previousFlags) + $flags | Where-Object { $_ }) -join [char]31
    $manifest = 'src-tauri/Cargo.toml'
    $crate = cargo metadata --format-version 1 --manifest-path $manifest --locked --no-deps | ConvertFrom-Json -AsHashtable
    if ($crate.packages[0].version -ne $version) { throw 'Cargo package version mismatch.' }
    pnpm.cmd check
    & "$PSScriptRoot/notices.ps1"
    pnpm.cmd tauri build --ci --bundles nsis --config src-tauri/tauri.release.conf.json
    cargo test --release --locked --manifest-path $manifest --features tauri/custom-protocol
    $binary = [IO.File]::ReadAllBytes((Join-Path $PWD 'src-tauri/target/release/lamma.exe'))
    if ([Text.Encoding]::ASCII.GetString($binary).Contains($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'A local profile path was found in the release build.'
    }
    $built = "src-tauri/target/release/bundle/nsis/Lamma_$($version)_x64-setup.exe"
    Copy-Item -LiteralPath $built -Destination $installer -Force

    if ($Stage -eq 'Build') {
        # A fresh runner can verify the signature with the app's own updater test.
        $tests = cargo test --release --locked --manifest-path $manifest --features tauri/custom-protocol --no-run --message-format json |
            ForEach-Object { $_ | ConvertFrom-Json -AsHashtable } |
            Where-Object { $_.target.name -eq 'lamma' -and $_.profile.test -and $_.executable }
        if (@($tests).Count -ne 1 -or !$tests.executable) { throw 'Expected one Lamma test executable.' }
        Copy-Item -LiteralPath $tests.executable -Destination $verifier -Force
    }
}

function Sign-Installer {
    # Read a local Windows user-protected key only for the signing process.
    $localKey = Join-Path $env:LOCALAPPDATA 'LammaSigning/updater.dpapi'
    $useLocalKey = !$env:TAURI_SIGNING_PRIVATE_KEY -and !$env:TAURI_SIGNING_PRIVATE_KEY_PATH
    if ($env:GITHUB_ACTIONS -and $useLocalKey) { throw 'Missing the updater signing secret.' }
    try {
        if ($useLocalKey) {
            $bytes = [Security.Cryptography.ProtectedData]::Unprotect(
                [IO.File]::ReadAllBytes($localKey), $null,
                [Security.Cryptography.DataProtectionScope]::CurrentUser)
            $env:TAURI_SIGNING_PRIVATE_KEY = [Text.Encoding]::UTF8.GetString($bytes).Trim()
            [Array]::Clear($bytes, 0, $bytes.Length)
        }
        & '.\node_modules\.bin\tauri.cmd' signer sign --app-version $version $installer *> $null
        if ($LASTEXITCODE -ne 0) { throw 'Signing failed.' }
    } finally {
        if ($useLocalKey) { Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue }
    }

    $notesFile = ".github/release-notes/$version.json"
    if (Test-Path -LiteralPath $notesFile) {
        $localized = Get-Content -Raw -LiteralPath $notesFile | ConvertFrom-Json
        if (!$Notes) { $Notes = $localized.en }
        if (!$ArabicNotes) { $ArabicNotes = $localized.ar }
    }
    $metadata = [ordered]@{
        version = $version
        notes = $(if ($Notes) { $Notes } else { "Lamma $version for Windows" })
        notes_ar = $(if ($ArabicNotes) { $ArabicNotes } else { "لَمّة $version لنظام ويندوز" })
        pub_date = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
        size = (Get-Item -LiteralPath $installer).Length
        platforms = @{
            'windows-x86_64' = @{
                url = "https://github.com/basam999/Lamma/releases/download/v$version/$asset"
                signature = (Get-Content -LiteralPath "$installer.sig" -Raw).Trim()
            }
        }
    }
    $metadata | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 -LiteralPath "$output/latest.json"
}

function Confirm-Installer {
    if ($Stage -eq 'All') {
        $result = cargo test --release --locked --manifest-path src-tauri/Cargo.toml --features tauri/custom-protocol -- --ignored --exact updates::tests::signed_package
    } else {
        Push-Location src-tauri
        try {
            # The release test binary uses the Windows GUI subsystem. Pipe its
            # output so PowerShell waits for the process before reading its exit code.
            $result = & $verifier --ignored --exact updates::tests::signed_package | Out-String
        } finally {
            Pop-Location
        }
    }
    $result | Write-Output
    if ($LASTEXITCODE -ne 0 -or !($result -match 'test result: ok\. 1 passed')) {
        throw 'Failed to verify the update.'
    }
    $checksums = foreach ($file in @($asset, "$asset.sig", 'latest.json')) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $output $file) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $file"
    }
    # The publishing runner verifies these Windows artifacts on Linux.
    [IO.File]::WriteAllText("$output/SHA256SUMS.txt", ($checksums -join "`n") + "`n", [Text.Encoding]::ASCII)
    Write-Output "Verified Lamma v$version in $output"
}

$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$previousCargoHome = $env:CARGO_HOME
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $version = (Get-Content -Raw 'package.json' | ConvertFrom-Json).version
    $config = Get-Content -Raw 'src-tauri/tauri.conf.json' | ConvertFrom-Json
    if ($version -ne $config.version -or $version -notmatch '^\d+\.\d+\.\d+$') {
        throw 'Use the same stable version in package.json and tauri.conf.json.'
    }
    $asset = 'Lamma-Setup.exe'
    $output = Join-Path $PWD 'release'
    [void](New-Item -ItemType Directory -Force -Path $output)
    $installer = Join-Path $output $asset
    $verifier = Join-Path $output 'verify-update.exe'
    if ($Stage -in 'All', 'Build') { Build-Installer }
    if ((Get-Item -LiteralPath $installer).VersionInfo.ProductVersion -ne $version) {
        throw 'Installer version mismatch.'
    }
    if ($Stage -in 'All', 'Sign') { Sign-Installer }
    if ($Stage -in 'All', 'Verify') { Confirm-Installer }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    $env:CARGO_HOME = $previousCargoHome
    Pop-Location
}
