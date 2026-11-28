[CmdletBinding()]
param(
 [Parameter(Mandatory)][string]$Hub,
 [Parameter(Mandatory)][string]$Output,
 [switch]$Test
)
$ErrorActionPreference='Stop'
$here=$PSScriptRoot
$hubPath=(Resolve-Path -LiteralPath $Hub).Path
$outputPath=[IO.Path]::GetFullPath($Output)
$target='x86_64-pc-windows-msvc'
# Target-specific settings keep host proc macros buildable while baking the VC runtime into Setup.
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS='-C target-feature=+crt-static'
if(-not $env:CARGO_TARGET_DIR){$env:CARGO_TARGET_DIR=Join-Path $env:LOCALAPPDATA 'SatisHostBuild\native-setup-target'}
$manifest=Join-Path $here 'setup\Cargo.toml'
$native=Join-Path $env:CARGO_TARGET_DIR "$target\release\satishost-setup.exe"
$scratch=Join-Path ([IO.Path]::GetTempPath()) ('satishost-package-'+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $scratch | Out-Null
try {
 & cargo build --target $target --manifest-path $manifest --release --locked --features installed-uninstaller
 if($LASTEXITCODE){throw 'Uninstaller build failed.'}
 $uninstaller=Join-Path $scratch 'Uninstall SatisHost.exe'
 Copy-Item -LiteralPath $native -Destination $uninstaller
 & cargo build --target $target --manifest-path $manifest --release --locked
 if($LASTEXITCODE){throw 'Installer build failed.'}
 $hubVersion=(Get-Item -LiteralPath $hubPath).VersionInfo.ProductVersion
 $setupVersion=(Get-Item -LiteralPath $native).VersionInfo.ProductVersion
 $toolVersion=(Get-Item -LiteralPath $uninstaller).VersionInfo.ProductVersion
 if(-not $hubVersion -or $hubVersion -ne $setupVersion -or $hubVersion -ne $toolVersion) {
  throw "App, Setup and Uninstaller must report the same version. Found app=$hubVersion, setup=$setupVersion, uninstaller=$toolVersion."
 }
 & python (Join-Path $here 'make_setup.py') $hubPath $native $outputPath --uninstaller $uninstaller
 if($LASTEXITCODE){throw 'Packing failed.'}
} finally {
 Remove-Item -LiteralPath $scratch -Recurse -Force
}
if($Test){
 $report=Join-Path ([IO.Path]::GetTempPath()) ('satishost-setup-qa-'+[Guid]::NewGuid().ToString('N')+'.txt')
 try{
  $p=Start-Process -FilePath $outputPath -ArgumentList ('--self-test "'+$report+'"') -Wait -PassThru -WindowStyle Hidden
  if(Test-Path -LiteralPath $report){Get-Content -LiteralPath $report}
  if($p.ExitCode){throw 'Isolated setup/repair/uninstall test failed.'}
 }finally{if(Test-Path -LiteralPath $report){Remove-Item -LiteralPath $report}}
}
