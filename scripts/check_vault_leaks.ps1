# Fail on literal EC addresses introduced outside the isolated hardware vault.
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
$registry = Get-Content -Raw -LiteralPath 'src-tauri/config/ec_registry.json' | ConvertFrom-Json
$patterns = foreach ($v in ($registry.ec.PSObject.Properties.Value | Sort-Object -Unique)) {
    '{0}|0x0*{1:x}' -f [int]$v, [int]$v
}
$literal = '(?i)(?<![0-9a-f])(?:' + ($patterns -join '|') + ')(?![0-9a-f])'
# Scan all raw calls, plus additions since the last pre-gate release.
$paths = git ls-files -co --exclude-standard -- 'src-tauri/src/*.rs' 'src-tauri/crates/*/src/*.rs' 'src/*.tsx' 'src/*.ts'
if ($LASTEXITCODE -or !$paths) { throw 'No source paths found' }
$errors = foreach ($path in $paths) {
    if ($path -match '/hal/') { continue }
    Select-String -LiteralPath $path -Pattern ('(?i)(?:read_ec|write_ec|ec_read|ec_write)\s*\(\s*' + $literal)
}
if ($errors) { $errors | ForEach-Object { Write-Host $_ }; throw 'Raw EC address in driver call' }
$diff = git diff --no-ext-diff -U0 60ff655c29a1f855e393403a6ce0e5dbacccd72d -- 'src-tauri/src/*.rs' 'src-tauri/crates/*/src/*.rs' 'src/*.tsx' 'src/*.ts' ':(exclude,glob)**/hal/**'
if ($LASTEXITCODE) { throw 'Missing vault baseline' }
$leaks = $diff | Where-Object { $_ -match '^\+[^+]' -and $_ -match $literal }
if ($leaks) { $leaks | ForEach-Object { Write-Host $_ }; throw 'New literal EC address outside HAL' }
Write-Host 'EC vault check passed.'
