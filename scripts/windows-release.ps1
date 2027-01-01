#Requires -Version 7.0
# Run from a trusted checkout. This prepares release assets locally and does not publish them.
param(
    [Parameter(Mandatory)][string]$Notes,
    [Parameter(Mandatory)][string]$ArabicNotes
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$previousCargoHome = $env:CARGO_HOME
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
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
    $project = Get-Content -Raw 'package.json' | ConvertFrom-Json
    $config = Get-Content -Raw 'src-tauri/tauri.conf.json' | ConvertFrom-Json
    $version = $project.version
    if ($version -ne $config.version -or $version -notmatch '^\d+\.\d+\.\d+$') {
        throw 'Use the same stable version in package.json and tauri.conf.json.'
    }
    $asset = 'Lamma-Setup.exe'
    $output = Join-Path $PWD 'release'
    [void](New-Item -ItemType Directory -Force -Path $output)
    $installer = Join-Path $output $asset
    $manifest = 'src-tauri/Cargo.toml'
    pnpm.cmd check
    & "$PSScriptRoot/notices.ps1"
    pnpm.cmd tauri build --ci --bundles nsis --config src-tauri/tauri.release.conf.json
    cargo test --release --locked --manifest-path $manifest --features tauri/custom-protocol
    $binary = [IO.File]::ReadAllBytes((Join-Path $PWD 'src-tauri/target/release/lamma.exe'))
    if ([Text.Encoding]::ASCII.GetString($binary).Contains($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'A local profile path was found in the release build.'
    }
    $built = "src-tauri/target/release/bundle/nsis/Lamma_$($version)_x64-setup.exe"
    if ((Get-Item -LiteralPath $built).VersionInfo.ProductVersion -ne $version) {
        throw 'Installer version mismatch.'
    }
    Copy-Item -LiteralPath $built -Destination $installer -Force

    # Read a local Windows user-protected key only for the signing process.
    $localKey = Join-Path $env:LOCALAPPDATA 'LammaSigning/updater.dpapi'
    $useLocalKey = !$env:TAURI_SIGNING_PRIVATE_KEY -and !$env:TAURI_SIGNING_PRIVATE_KEY_PATH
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

    $metadata = [ordered]@{
        version = $version
        notes = $Notes
        notes_ar = $ArabicNotes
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
    cargo test --release --locked --manifest-path $manifest --features tauri/custom-protocol -- --ignored --exact updates::tests::signed_package
    if ($LASTEXITCODE -ne 0) { throw 'Failed to verify the update.' }
    $checksums = foreach ($file in @($asset, "$asset.sig", 'latest.json')) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $output $file) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $file"
    }
    $checksums | Set-Content -Encoding ascii -LiteralPath "$output/SHA256SUMS.txt"
    Write-Output "Verified Lamma v$version in $output"
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    $env:CARGO_HOME = $previousCargoHome
    Pop-Location
}
