#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    function Invoke-CheckedCargo {
        & cargo @args
        if ($LASTEXITCODE) { throw "Cargo failed: $args" }
    }
    Invoke-CheckedCargo fmt --all '--' --check
    Invoke-CheckedCargo test --locked --workspace --release
    Invoke-CheckedCargo clippy --locked --workspace --release --all-targets '--' -D warnings
    Invoke-CheckedCargo build --locked --release
    $exe = Join-Path $PWD 'target\release\rustclean.exe'
    $shellPath = (Get-Process -Id $PID).Path
    $running = @(& $exe processes --path $shellPath --json | ConvertFrom-Json)
    if ($PID -notin $running.pid) { throw 'Current shell was not detected' }
    $apps = @(& $exe list --json | ConvertFrom-Json)
    if (!$apps.Count -or !$apps[0].id) { throw 'Failed to enumerate Windows applications' }
    $id = [guid]::NewGuid().ToString('N')
    $dir = New-Item -ItemType Directory -Path (Join-Path $PWD "target\演示 程序 $id")
    $file = Join-Path $dir.FullName 'sample.exe'
    $sample = "Not executable $id"
    try {
        [IO.File]::WriteAllText($file, $sample)
        $info = & $exe info --path $file --json | ConvertFrom-Json
        if ($info.location -ne $file) { throw 'Unexpected target for unmatched executable' }
        $scan = @(& $exe uninstall --force --path $dir.FullName --dry-run --json | ConvertFrom-Json)
        if ($scan[0].path -ne $dir.FullName -or $scan[0].bytes -ne $sample.Length) {
            throw 'Incorrect scan for portable directory'
        }
        if ([IO.File]::ReadAllText($file) -ne $sample) { throw 'Dry run changed test contents' }
        $peer = New-Item -ItemType Directory -Path (Join-Path $PWD "target\peer-$id")
        $junction = Join-Path $dir.FullName 'linked'
        try {
            New-Item -ItemType Junction -Path $junction -Target $peer.FullName | Out-Null
            $blocked = @(& $exe clean --path $dir.FullName --dry-run --json | ConvertFrom-Json)
            if ($blocked[0].risk -ne 'Protected') { throw 'Failed to protect junction' }
        } finally {
            if ([IO.Directory]::Exists($junction)) { [IO.Directory]::Delete($junction, $false) }
            [IO.Directory]::Delete($peer.FullName, $false)
        }
        $system = @(& $exe clean --path $env:SystemRoot --dry-run --json | ConvertFrom-Json)
        if (!($system | Where-Object { $_.path -eq $env:SystemRoot -and $_.risk -eq 'Protected' })) {
            throw 'System root was not protected'
        }
    } finally {
        if ([IO.File]::Exists($file) -and [IO.File]::ReadAllText($file) -eq $sample) {
            [IO.File]::Delete($file)
        }
        [IO.Directory]::Delete($dir.FullName, $false)
    }
    $dist=New-Item -ItemType Directory -Force -Path 'dist'
    Copy-Item -LiteralPath $exe -Destination (Join-Path $dist.FullName 'RustClean.exe')
    Write-Host "Verified $($apps.Count) applications, directory preview and system root protection."
} finally {
    Pop-Location
}

