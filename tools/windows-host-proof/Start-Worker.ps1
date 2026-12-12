#Requires -Version 7.6
$ErrorActionPreference = 'Stop'
$PSModuleAutoLoadingPreference = 'None'
Import-Module ([IO.Path]::Combine($PSHOME,'Microsoft.PowerShell.Commands.Utility.dll'))
Add-Type -TypeDefinition ([IO.File]::ReadAllText("$PSScriptRoot/AzdPim.WindowsCheckpoint.cs")) -CompilerOptions '/define:AZDPIM_WINDOWS_OFFLINE'
& "$PSScriptRoot/worker.ps1"
exit $LASTEXITCODE
