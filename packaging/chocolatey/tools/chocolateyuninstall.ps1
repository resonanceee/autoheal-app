$ErrorActionPreference = 'Stop'

$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  softwareName   = 'Autoheal'
  fileType       = 'exe'
  # /S keeps the user's history and settings; the uninstaller still stops and removes the service.
  silentArgs     = '/S'
  validExitCodes = @(0)
}

# Exact name, so another product whose name starts with "Autoheal" is never matched.
[array]$key = Get-UninstallRegistryKey -SoftwareName $packageArgs['softwareName'] | Where-Object { $_.DisplayName -eq 'Autoheal' }

if ($key.Count -eq 1) {
  # The installer writes UninstallString as "C:\Program Files\Autoheal\uninstall.exe" in quotes.
  $packageArgs['file'] = $key[0].UninstallString.Trim('"')
  Uninstall-ChocolateyPackage @packageArgs
} elseif ($key.Count -eq 0) {
  Write-Warning "$($packageArgs['packageName']) has already been uninstalled by other means."
} else {
  Write-Warning "$($key.Count) matches found. To prevent accidental data loss, nothing was uninstalled."
  $key | ForEach-Object { Write-Warning "- $($_.DisplayName)" }
}
