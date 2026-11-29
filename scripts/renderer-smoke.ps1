[CmdletBinding()]
param(
    [ValidateSet("Quick", "Matrix")]
    [string]$Mode = "Quick",

    [string]$CaseName,

    [switch]$SkipBuild,

    [ValidateRange(1, 3600)]
    [int]$TimeoutSeconds = 180
)

$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$scenePath = Join-Path $repoRoot "assets\scenes\renderer_smoke.bse-scene"
$hdrPath = Join-Path $repoRoot "assets\environments\dikhololo_night_2k.hdr"
$binaryPath = Join-Path $repoRoot "target\release\bone_smashing_engine.exe"

if (-not (Test-Path $scenePath -PathType Leaf)) {
    throw "Smoke scene not found: $scenePath"
}
if (-not (Test-Path $hdrPath -PathType Leaf)) {
    throw "Tracked HDR environment not found: $hdrPath"
}

if (-not $SkipBuild) {
    Push-Location $repoRoot
    try {
        & cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Pop-Location
    }
}
if (-not (Test-Path $binaryPath -PathType Leaf)) {
    throw "Release executable not found: $binaryPath (build it or omit -SkipBuild)"
}

$cases = @()
if ($Mode -eq "Quick") {
    $cases += [pscustomobject]@{ Name = "baseline"; Scale = 1.0; Msaa = 1; Shadows = $true; Pcf = 8 }
    foreach ($scale in @(0.5, 0.75)) {
        $cases += [pscustomobject]@{ Name = "scale-$scale"; Scale = $scale; Msaa = 1; Shadows = $true; Pcf = 8 }
    }
    foreach ($samples in @(2, 4, 8)) {
        $cases += [pscustomobject]@{ Name = "msaa-$samples"; Scale = 1.0; Msaa = $samples; Shadows = $true; Pcf = 8 }
    }
    $cases += [pscustomobject]@{ Name = "shadows-off"; Scale = 1.0; Msaa = 1; Shadows = $false; Pcf = 8 }
    foreach ($samples in @(2, 16)) {
        $cases += [pscustomobject]@{ Name = "pcf-$samples"; Scale = 1.0; Msaa = 1; Shadows = $true; Pcf = $samples }
    }
}
else {
    foreach ($scale in @(0.5, 0.75, 1.0)) {
        foreach ($msaa in @(1, 2, 4, 8)) {
            $cases += [pscustomobject]@{ Name = "scale-$scale-msaa-$msaa"; Scale = $scale; Msaa = $msaa; Shadows = $true; Pcf = 8 }
        }
    }
    $cases += [pscustomobject]@{ Name = "shadows-off"; Scale = 1.0; Msaa = 1; Shadows = $false; Pcf = 8 }
    foreach ($samples in @(2, 16)) {
        $cases += [pscustomobject]@{ Name = "pcf-$samples"; Scale = 1.0; Msaa = 1; Shadows = $true; Pcf = $samples }
    }
}
if ($CaseName) {
    $cases = @($cases | Where-Object Name -eq $CaseName)
    if ($cases.Count -eq 0) {
        throw "Unknown case '$CaseName' for mode $Mode"
    }
}

$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$outputDirectory = Join-Path $repoRoot "target\renderer-smoke\$timestamp"
$null = New-Item -ItemType Directory -Path $outputDirectory -Force
$results = [System.Collections.Generic.List[object]]::new()
$invariant = [Globalization.CultureInfo]::InvariantCulture

function ConvertTo-ProcessArgument([string]$Value) {
    '"' + $Value.Replace('"', '\"') + '"'
}

function Get-NormalizedFullPath([string]$Path) {
    $fullPath = [IO.Path]::GetFullPath($Path)
    if ($fullPath.StartsWith("\\?\UNC\", [StringComparison]::OrdinalIgnoreCase)) {
        return "\\" + $fullPath.Substring(8)
    }
    if ($fullPath.StartsWith("\\?\", [StringComparison]::OrdinalIgnoreCase)) {
        return $fullPath.Substring(4)
    }
    return $fullPath
}

$expectedScene = Get-NormalizedFullPath $scenePath
$expectedHdr = Get-NormalizedFullPath $hdrPath

foreach ($case in $cases) {
    Write-Host "[$($results.Count + 1)/$($cases.Count)] $($case.Name)"
    $runDirectory = Join-Path $outputDirectory $case.Name
    $profileRoot = Join-Path $runDirectory "appdata"
    $null = New-Item -ItemType Directory -Path $profileRoot -Force
    $stdoutPath = Join-Path $runDirectory "stdout.log"
    $stderrPath = Join-Path $runDirectory "stderr.log"

    $arguments = @(
        "--benchmark",
        "--benchmark-scene", $scenePath,
        "--benchmark-size", "1280x720",
        "--benchmark-render-scale", $case.Scale.ToString($invariant),
        "--benchmark-shadow-pcf-samples", $case.Pcf.ToString($invariant),
        "--benchmark-msaa-samples", $case.Msaa.ToString($invariant)
    )
    if ($case.Shadows) {
        $arguments += "--benchmark-shadows"
    }
    else {
        $arguments += "--benchmark-no-shadows"
    }

    $startInfo = [System.Diagnostics.ProcessStartInfo]::new()
    $startInfo.FileName = $binaryPath
    $startInfo.WorkingDirectory = $repoRoot
    $startInfo.Arguments = (($arguments | ForEach-Object { ConvertTo-ProcessArgument ([string]$_) }) -join " ")
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.EnvironmentVariables["APPDATA"] = $profileRoot

    $process = [System.Diagnostics.Process]::new()
    $process.StartInfo = $startInfo
    $startedAt = Get-Date
    if (-not $process.Start()) {
        throw "Could not start benchmark process for $($case.Name)"
    }
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
        $process.Kill()
        $process.WaitForExit()
        [IO.File]::WriteAllText($stdoutPath, $stdoutTask.Result)
        [IO.File]::WriteAllText($stderrPath, $stderrTask.Result)
        throw "Benchmark timed out after $TimeoutSeconds seconds: $($case.Name). Logs: $runDirectory"
    }
    $stdout = $stdoutTask.Result
    $stderr = $stderrTask.Result
    $exitCode = $process.ExitCode
    [IO.File]::WriteAllText($stdoutPath, $stdout)
    [IO.File]::WriteAllText($stderrPath, $stderr)
    $process.Dispose()

    if ($exitCode -ne 0) {
        throw "Benchmark failed ($($case.Name), exit $exitCode). Logs: $runDirectory"
    }
    if ($stdout -notmatch "Benchmark run\s+\d+/\d+:") {
        throw "Benchmark did not report a completed profile capture for $($case.Name). Logs: $runDirectory"
    }

    $profileDirectory = Join-Path $profileRoot "MyEngine\profile_logs"
    $profiles = @(Get-ChildItem $profileDirectory -Filter "profile-*.json" -File -ErrorAction SilentlyContinue)
    if ($profiles.Count -ne 1) {
        throw "Expected one profile JSON for $($case.Name), found $($profiles.Count). Logs: $runDirectory"
    }
    $profile = Get-Content $profiles[0].FullName -Raw | ConvertFrom-Json
    if ((Get-NormalizedFullPath $profile.scene_path) -ne $expectedScene) {
        throw "Profile scene path mismatch for $($case.Name): $($profile.scene_path)"
    }
    if ([string]::IsNullOrWhiteSpace($profile.render.environment_path) -or
        (Get-NormalizedFullPath $profile.render.environment_path) -ne $expectedHdr -or
        $profile.render.environment_mip_count -lt 1 -or
        [string]::IsNullOrWhiteSpace($profile.render.environment_name)) {
        throw "HDR environment was not confirmed in the captured profile for $($case.Name)"
    }
    if ($profile.scene.objects -lt 6 -or $profile.samples.Count -lt 1) {
        throw "Profile is missing scene objects or captured samples for $($case.Name)"
    }

    $actual = $profile.render
    $scaleMatches = [Math]::Abs([double]$actual.render_scale - [double]$case.Scale) -lt 0.001
    $shadowsMatch = [bool]$actual.shadows_enabled -eq [bool]$case.Shadows
    $pcfMatches = [int]$actual.shadow_pcf_samples -eq [int]$case.Pcf
    if (-not $scaleMatches -or -not $shadowsMatch -or -not $pcfMatches) {
        throw "Profile settings mismatch for $($case.Name); see $($profiles[0].FullName)"
    }
    $status = if ([int]$actual.msaa_samples -eq [int]$case.Msaa) { "PASS" } else { "SKIP_UNSUPPORTED_MSAA" }
    $results.Add([pscustomobject]@{
        Case = $case.Name
        Status = $status
        RequestedMsaa = $case.Msaa
        ActualMsaa = $actual.msaa_samples
        RenderScale = $actual.render_scale
        Shadows = $actual.shadows_enabled
        PcfSamples = $actual.shadow_pcf_samples
        Adapter = $profile.gpu_adapter
        CpuFrameMedianMs = $profile.summary.cpu_frame_ms.median
        GpuRenderMedianMs = $profile.summary.gpu_render_ms.median
        Profile = $profiles[0].FullName
        DurationSeconds = [Math]::Round(((Get-Date) - $startedAt).TotalSeconds, 1)
    })
    Write-Host "  $status (MSAA $($actual.msaa_samples)x; adapter: $($profile.gpu_adapter))"
}

$summaryPath = Join-Path $outputDirectory "summary.csv"
$results | Export-Csv -Path $summaryPath -NoTypeInformation -Encoding UTF8
$passed = @($results | Where-Object Status -eq "PASS").Count
$skipped = @($results | Where-Object Status -eq "SKIP_UNSUPPORTED_MSAA").Count
Write-Host ""
Write-Host "Renderer smoke complete: $passed passed, $skipped skipped (unsupported MSAA)"
Write-Host "Summary: $summaryPath"
