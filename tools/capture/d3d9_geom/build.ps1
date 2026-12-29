param(
    [Parameter(Mandatory = $true)]
    [string]$OutDir,
    [switch]$RunTests
)
$ErrorActionPreference = 'Stop'

# Refuse to place compiled binaries or object files inside the repository source tree.
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path.TrimEnd('\')
$resolvedOut = [System.IO.Path]::GetFullPath($OutDir).TrimEnd('\')
if ($resolvedOut.Equals($repoRoot, [System.StringComparison]::OrdinalIgnoreCase) -or
    $resolvedOut.StartsWith("$repoRoot\", [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "Refusing to build inside the repository ($repoRoot). Pass an external private -OutDir."
}

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswhere)) {
    throw "vswhere.exe not found; install Visual Studio Build Tools with x86 C++ tools and Windows SDK."
}
$vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vsPath) {
    throw "Visual Studio x86 C++ build tools not found."
}
$vcvars = Join-Path $vsPath "VC\Auxiliary\Build\vcvars32.bat"
if (-not (Test-Path $vcvars)) {
    throw "vcvars32.bat not found at $vcvars"
}

New-Item -ItemType Directory -Force -Path $resolvedOut | Out-Null
$src = Join-Path $PSScriptRoot "d3d9_geom.cpp"
$def = Join-Path $PSScriptRoot "d3d9.def"
$dll = Join-Path $resolvedOut "d3d9.dll"
$obj = Join-Path $resolvedOut "d3d9_geom.obj"

$cmd = "`"$vcvars`" >nul && cl /nologo /std:c++17 /O2 /MT /W4 /WX /EHsc /LD `"$src`" user32.lib /Fo:`"$obj`" /Fe:`"$dll`" /link /DEF:`"$def`" /INCREMENTAL:NO /OPT:REF /OPT:ICF"
cmd /c $cmd
if ($LASTEXITCODE -ne 0) {
    throw "cl.exe failed with exit code $LASTEXITCODE"
}
Write-Host "Built 32-bit filtered D3D9 geometry-only proxy: $dll"

if ($RunTests) {
    $testSrc = Join-Path $PSScriptRoot "tests\d3d9_geom_test.cpp"
    $testObj = Join-Path $resolvedOut "d3d9_geom_test.obj"
    $testExe = Join-Path $resolvedOut "d3d9_geom_test.exe"
    $tcmd = "`"$vcvars`" >nul && cl /nologo /std:c++17 /O2 /MT /W4 /WX /EHsc /I`"$PSScriptRoot`" `"$testSrc`" user32.lib /Fo:`"$testObj`" /Fe:`"$testExe`""
    cmd /c $tcmd
    if ($LASTEXITCODE -ne 0) {
        throw "d3d9_geom_test.cpp compilation failed with exit code $LASTEXITCODE"
    }
    & $testExe
    if ($LASTEXITCODE -ne 0) {
        throw "d3d9_geom_test.exe failed with exit code $LASTEXITCODE"
    }
    Write-Host "Passed runtime shader/texture exclusion & COM proxy suite: $testExe"
}
