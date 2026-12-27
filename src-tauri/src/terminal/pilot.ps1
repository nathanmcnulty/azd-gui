$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $project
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

if ($action -eq 'up') {
    $subscription = $reviewed['AZURE_SUBSCRIPTION_ID']
    $workspaceId = $reviewed[$workspaceKey]
    if ($workspaceId -notmatch "^/subscriptions/$subscription/resourceGroups/([^/]+)/providers/Microsoft\.OperationalInsights/workspaces/[A-Za-z0-9-]+$" -or
        $Matches[1] -eq $reviewed['AZURE_RESOURCE_GROUP']) {
        throw 'Choose a shared workspace outside the deployment group in the selected subscription.'
    }
    $group = $Matches[1]
    $groupInfo = & $az group show --name $group --subscription $subscription --query '{environment:tags."azd-env-name"}' -o json --only-show-errors
    if ($LASTEXITCODE -ne 0 -or -not $groupInfo) {
        throw 'Cannot verify the shared workspace resource group.'
    }
    $groupMetadata = $groupInfo | ConvertFrom-Json -AsHashtable
    if ($null -eq $groupMetadata -or -not $groupMetadata.Contains('environment')) {
        throw 'Cannot verify the shared workspace resource group.'
    }
    if ($groupMetadata.environment) {
        throw 'Choose a shared workspace in an independently managed group outside azd teardown.'
    }
    $raw = & $az resource show --ids $workspaceId --subscription $subscription --query '{id:id,location:location,state:properties.provisioningState}' -o json --only-show-errors
    if ($LASTEXITCODE -ne 0 -or -not $raw) {
        throw 'Cannot read the selected shared workspace.'
    }
    $workspace = $raw | ConvertFrom-Json
    if ($workspace.id -ne $workspaceId -or $workspace.state -ne 'Succeeded' -or
        $workspace.location -ne $reviewed[$regionKey]) {
        throw 'The workspace identity, provisioning state or location does not match the reviewed binding.'
    }
}

& $azd $action --environment $environment
