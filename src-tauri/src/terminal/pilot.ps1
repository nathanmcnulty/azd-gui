$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $project
if ([Console]::IsInputRedirected) {
    throw 'Open an interactive terminal for this pilot.'
}

Get-ChildItem Env: | Where-Object {
    $_.Name -match '^AZD_(PIM|CA)_' -or $_.Name -in @(
        'CI', 'AZURE_ENV_NAME', 'AZURE_TENANT_ID', 'AZURE_SUBSCRIPTION_ID',
        'AZURE_RESOURCE_GROUP', 'AZURE_LOCATION', 'AZD_GUI_AZURE_CLOUD'
    )
} | Remove-Item
$env:AZD_NON_INTERACTIVE = 'false'

foreach ($key in $reviewed.Keys) {
    $value = & $azd env get-value $key --environment $environment --no-prompt 2>$null
    if (($LASTEXITCODE -ne 0 -and $reviewed[$key] -ne '') -or
        ($value -join [Environment]::NewLine) -cne $reviewed[$key]) {
        throw "Saved environment value $key changed after the GUI review."
    }
}

& $azd $action --environment $environment
