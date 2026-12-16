$ErrorActionPreference = 'Stop'

# 64-bit only: no 32-bit build exists, so Chocolatey refuses on 32-bit Windows.
$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  fileType       = 'exe'
  url64bit       = 'https://github.com/resonanceee/autoheal-app/releases/download/v0.9.1/Autoheal_0.9.1_x64-setup.exe'
  checksum64     = '781C9121D15C015FE31E272090FB3396844095CE65B137FC360BFEAEEE8BC237'
  checksumType64 = 'sha256'
  softwareName   = 'Autoheal'
  silentArgs     = '/S'
  validExitCodes = @(0)
}

Install-ChocolateyPackage @packageArgs
