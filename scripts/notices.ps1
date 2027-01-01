#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$meta = cargo metadata --format-version 1 --manifest-path src-tauri/Cargo.toml --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json -AsHashtable
if ($LASTEXITCODE -ne 0){throw 'Could not inspect Cargo dependencies.'}
$nodes=@{}
foreach($node in $meta.resolve.nodes){$nodes[$node.id]=$node}
$selected=[System.Collections.Generic.HashSet[string]]::new()
function Add-LammaDependency([string]$id) {
    if($selected.Add($id)){
        foreach($dependency in $nodes[$id].deps){
            if($dependency.dep_kinds | Where-Object {$null -eq $_.kind}){Add-LammaDependency $dependency.pkg}
        }
    }
}
Add-LammaDependency $meta.resolve.root
$packages=$meta.packages | Where-Object {$_.id -ne $meta.resolve.root -and $selected.Contains($_.id)}

$notices = [ordered]@{}
$index = [Text.StringBuilder]::new()
[void]$index.AppendLine('Lamma for Windows - Third-party notices')
[void]$index.AppendLine('This software is based in part on the work of the Independent JPEG Group.')
[void]$index.AppendLine('Source for the listed crates, including unmodified MPL components, is available at the URLs below.')
$mit = [IO.File]::ReadAllText((Join-Path $PWD 'LICENSE'))
foreach ($p in ($packages | Sort-Object name, version)) {
    $dir = Split-Path -Parent $p.manifest_path
    $label = "$($p.name) $($p.version)"
    [void]$index.AppendLine("$label | $($p.license) | https://crates.io/crates/$($p.name)/$($p.version)")
    $texts = @(Get-ChildItem -LiteralPath $dir -File |
        Where-Object Name -Match '^(COPYING|LICENSE|LICENCE|UNLICENSE|NOTICE|COPYRIGHT)' |
        ForEach-Object { [IO.File]::ReadAllText($_.FullName) })
    # These crates share their license file with a parent package or workspace.
    if (!$texts.Count) {
        $texts = @(switch -Regex ($p.name) {
            '^webview2-com' { $mit.Replace('2026-2027 basam999', '2021 Bill Avery') }
            '^(idevice|plist-macro)$' { $mit.Replace('(c) 2026-2027 basam999', '2026 Jackson Coxson') }
            '^selectors$' { [IO.File]::ReadAllText((Join-Path (Split-Path ($packages | Where-Object name -eq 'cssparser' | Select-Object -First 1).manifest_path) 'LICENSE')) }
            '^alloc-stdlib$' { [IO.File]::ReadAllText((Join-Path (Split-Path ($packages | Where-Object name -eq 'alloc-no-stdlib' | Select-Object -First 1).manifest_path) 'LICENSE')) }
            default { throw "No license found for $label" }
        })
    }
    foreach ($text in $texts) {
        $text = $text.Trim()
        if (!$notices.Contains($text)) { $notices[$text] = @() }
        $notices[$text] += $label
    }
}
foreach ($entry in $notices.GetEnumerator()) {
    [void]$index.AppendLine()
    [void]$index.AppendLine(($entry.Value -join ', '))
    [void]$index.AppendLine($entry.Key)
}
[IO.File]::WriteAllText((Join-Path $PWD 'release/Third-party.txt'), $index.ToString())
