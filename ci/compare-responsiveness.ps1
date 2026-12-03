param(
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][string]$Report
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$env:CARGO_TARGET_DIR = Join-Path (Split-Path -Parent $Report) 'rustcel-comparison-target'

function Build-Test([string]$Root, [string]$Version) {
    Push-Location -LiteralPath $Root
    try {
        $compilerOutput = cargo +1.100.0 test --release --locked --bin RUSTCEL --no-run --message-format=json
        $code = $LASTEXITCODE
        $messages = $compilerOutput | ForEach-Object { ConvertFrom-Json -InputObject $_ }
        $messages | Where-Object reason -eq 'compiler-message' | ForEach-Object {
            if ($_.message.rendered) { Write-Host $_.message.rendered }
        }
        if ($code -ne 0) { throw "Falha ao compilar a medição em $Root." }
        $test = $messages | Where-Object {
            $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'RUSTCEL' -and $_.profile.test -and $_.executable
        } | Select-Object -Last 1
        if (!$test) { throw 'Executável de medição ausente.' }
        $binary = "$Report.$Version.exe"
        Copy-Item -LiteralPath $test.executable -Destination $binary
        return $binary
    } finally {
        Pop-Location
    }
}

# Compile the exact same measurement harness against the two versions.
$harness = Join-Path $Candidate 'src/responsiveness_bench.rs'
Copy-Item -LiteralPath $harness -Destination (Join-Path $Baseline 'src/responsiveness_bench.rs')
$baselineMain = (Resolve-Path -LiteralPath (Join-Path $Baseline 'src/main.rs')).Path
$baselineText = [IO.File]::ReadAllText($baselineMain)
$baselineText = $baselineText.Replace('#![windows_subsystem = "windows"]', '#![cfg_attr(not(test), windows_subsystem = "windows")]')
[IO.File]::WriteAllText($baselineMain, $baselineText + "`n#[cfg(all(test, windows))]`nmod responsiveness_bench;`n")
$binaries = @{baseline = (Build-Test $Baseline 'baseline'); candidate = (Build-Test $Candidate 'candidate')}

function Measure-Version([string]$Version, [int]$Rows) {
    $env:RUSTCEL_BENCH_VISIBLE_ROWS = [string]$Rows
    $exe = $binaries[$Version]
    $stdout = "$Report.stdout"
    $stderr = "$Report.stderr"
    $process = Start-Process -FilePath $exe -ArgumentList @('--ignored','--exact','responsiveness_bench::paired_case','--nocapture') `
        -RedirectStandardOutput $stdout -RedirectStandardError $stderr -WindowStyle Hidden -Wait -PassThru
    $result = Get-Content -LiteralPath $stdout
    Get-Content -LiteralPath $stderr | ForEach-Object { Write-Host $_ }
    $result | ForEach-Object { Write-Host $_ }
    $line = $result | Where-Object { $_ -like 'RUSTCEL_RESPONSIVENESS *' } | Select-Object -Last 1
    if (!$line -or $process.ExitCode -ne 0) { throw "Medição incompleta na versão $Version." }
    return ($line.Substring('RUSTCEL_RESPONSIVENESS '.Length) | ConvertFrom-Json)
}

function Median([double[]]$Measurements) {
    $sorted = @($Measurements | Sort-Object)
    return $sorted[[int][Math]::Floor($sorted.Count / 2)]
}

$runs = [System.Collections.Generic.List[object]]::new()
$comparisons = [System.Collections.Generic.List[object]]::new()
$issues = [System.Collections.Generic.List[string]]::new()
foreach ($rows in @(200000, 385889)) {
    # Warm both binaries before starting the paired measurements.
    $null = Measure-Version 'baseline' $rows
    $null = Measure-Version 'candidate' $rows
    for ($pair = 0; $pair -lt 7; $pair++) {
        $order = if ($pair % 2 -eq 0) { 'baseline', 'candidate' } else { 'candidate', 'baseline' }
        foreach ($version in $order) {
            $measurement = Measure-Version $version $rows
            $runs.Add([pscustomobject]@{rows = $rows; version = $version; pair = $pair; metrics = $measurement})
        }
    }
    foreach ($operation in @('font', 'filter', 'delete')) {
        $original = @($runs | Where-Object { $_.rows -eq $rows -and $_.version -eq 'baseline' })
        $updated = @($runs | Where-Object { $_.rows -eq $rows -and $_.version -eq 'candidate' })
        $baselineMedian = Median @($original | ForEach-Object { $_.metrics.$operation.total_ms })
        $candidateMedian = Median @($updated | ForEach-Object { $_.metrics.$operation.total_ms })
        $candidateFrame = Median @($updated | ForEach-Object { $_.metrics.$operation.max_frame_ms })
        $candidateGap = Median @($updated | ForEach-Object { $_.metrics.$operation.max_gap_ms })
        $peak = Median @($updated | ForEach-Object { $_.metrics.$operation.peak_mib })
        $comparisons.Add([pscustomobject]@{
            excluded = $rows; operation = $operation
            baseline_ms = $baselineMedian; candidate_ms = $candidateMedian
            frame_ms = $candidateFrame; gap_ms = $candidateGap; peak_mib = $peak
        })
        if ($rows -eq 385889 -and $candidateMedian -gt $baselineMedian) {
            $issues.Add("$operation ficou mais lento no cenário de $rows.")
        }
        if ($rows -eq 200000 -and $operation -in @('filter','delete') -and $candidateMedian -gt 5000) {
            $issues.Add("$operation passou de cinco segundos no cenário de $rows.")
        }
    }
}
[pscustomobject]@{comparisons = @($comparisons.ToArray()); runs = @($runs.ToArray()); failures = @($issues.ToArray())} |
    ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $Report -Encoding utf8
$comparisons | Format-Table -AutoSize | Out-String | Write-Host
if ($issues.Count) { throw ($issues -join ' ') }
