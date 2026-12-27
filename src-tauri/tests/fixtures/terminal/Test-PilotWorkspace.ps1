$ErrorActionPreference = 'Stop'
$dispatch = Join-Path $PSScriptRoot '../../../src/terminal/pilot.ps1'
$project = $PSScriptRoot
$environment = 'pilot.v1(test)'
$subscription = '11111111-1111-1111-1111-111111111111'
$workspaceId = "/subscriptions/$subscription/resourceGroups/foundation/providers/Microsoft.OperationalInsights/workspaces/shared"
$azd = {
    param($command)
    $global:LASTEXITCODE = 0
    if ($command -eq 'env' -and $args[0] -eq 'get-value') {
        if (($args | Select-Object -Skip 2) -join ',' -cne '--environment,pilot.v1(test),--no-prompt') {
            throw 'The environment read did not use the saved environment name.'
        }
        return $reviewed[$args[1]]
    }
    if ($args -join ',' -cne '--environment,pilot.v1(test)') {
        throw 'The terminal action did not use the saved environment name.'
    }
    $calls.Add($command)
}
$az = {
    param($command)
    $calls.Add($command)
    $global:LASTEXITCODE = 0
    switch ($command) {
        'group' {
            if ($args[2] -ne 'foundation' -or $args[4] -ne $subscription) {
                throw 'Unexpected workspace group scope.'
            }
            if ($unreadable) { $global:LASTEXITCODE = 1; return }
            @{ environment = $workspaceGroupTag } | ConvertTo-Json -Compress
        }
        'resource' {
            if ($args[2] -ne $workspaceId -or $args[4] -ne $subscription) {
                throw 'Unexpected workspace scope.'
            }
            @{ id = $workspaceId; location = $resourceLocation; state = 'Succeeded' } | ConvertTo-Json -Compress
        }
        default { throw "Unexpected Azure CLI command: $command" }
    }
}

foreach ($prefix in 'AZD_PIM_SENTINEL_WORKSPACE', 'AZD_CA_LOG_ANALYTICS_WORKSPACE') {
    $workspaceKey = "${prefix}_RESOURCE_ID"
    $regionKey = "${prefix}_LOCATION"
    $reviewed = @{
        AZURE_SUBSCRIPTION_ID = $subscription
        AZURE_RESOURCE_GROUP = 'pilot-owned'
        $workspaceKey = $workspaceId
        $regionKey = 'westus2'
    }
    $cases = @(
        @{ Action = 'up'; Tag = 'another-azd-env'; Location = 'westus2'; Calls = 'group'; Error = 'independently managed' }
        @{ Action = 'up'; Unreadable = $true; Location = 'westus2'; Calls = 'group'; Error = 'Cannot verify' }
        @{ Action = 'up'; Location = 'eastus'; Calls = 'group,resource'; Error = 'does not match' }
        @{ Action = 'up'; Location = 'westus2'; Calls = 'group,resource,up' }
        @{ Action = 'down'; Tag = 'another-azd-env'; Unreadable = $true; Calls = 'down' }
    )
    foreach ($case in $cases) {
        $calls = [System.Collections.Generic.List[string]]::new()
        $action = $case.Action
        $workspaceGroupTag = $case.Tag
        $unreadable = $case.Unreadable
        $resourceLocation = $case.Location
        $failure = ''
        try { & $dispatch } catch { $failure = $_.Exception.Message }
        if (($calls -join ',') -ne $case.Calls -or
            ($case.Error -and $failure -notlike "*$($case.Error)*") -or
            (-not $case.Error -and $failure)) {
            throw "$prefix ${action}: expected [$($case.Calls)] and '$($case.Error)', got [$calls] and '$failure'."
        }
    }
}
