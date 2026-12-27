# This module is embedded by the native host and loaded in its private worker.
Set-StrictMode -Version Latest
Add-Type -Path (Join-Path $PSScriptRoot 'AzdGui.GraphAdapter.dll')

function New-GraphSdkHttpClient($Context, $RequestContext, [System.Net.Http.DelegatingHandler]$Handler) {
    # Resolve the SDK's public client factory from its isolated load context.
    $name = 'Microsoft.Graph.PowerShell.Authentication.Core.Http.GraphHttpClientFactory'
    $factory = @([AppDomain]::CurrentDomain.GetAssemblies() | Where-Object { $_.GetName().Name -ceq 'Microsoft.Graph.Authentication.Core' } |
        ForEach-Object { $_.GetExportedTypes() } | Where-Object FullName -CEQ $name)
    if ($factory.Count -ne 1) { throw 'Graph PowerShell SDK request transport is unavailable.' }
    $handlers = [System.Net.Http.DelegatingHandler[]]@($Handler)
    $factory[0].GetMethod('Create').Invoke(
        $null, @($Context.PSObject.BaseObject, $RequestContext.PSObject.BaseObject, $handlers, $null, $false))
}

function New-OwnedGraphSession {
    param(
        [Parameter(Mandatory)][string]$BindingJson,
        [string]$AzureCliPath
    )

    $binding = ConvertFrom-Json -InputObject $BindingJson -ErrorAction Stop
    $connectOrReadContext = [Func[bool, AzdGui.GraphAdapter.GraphContext]]({
        param($interactive)
        if ($interactive) {
            Import-Module Microsoft.Graph.Authentication -MinimumVersion 2.42.0 -ErrorAction Stop
            $parameters = @{
                TenantId = $binding.tenantId; Scopes = [string[]]$binding.scopes
                LoginHint = $binding.account; ContextScope = 'Process'; Environment = 'Global'
                NoWelcome = $true; ErrorAction = 'Stop'
            }
            Microsoft.Graph.Authentication\Connect-MgGraph @parameters | Out-Null
            Microsoft.Graph.Authentication\Set-MgRequestContext -MaxRetry 0 -ClientTimeout 30 -ErrorAction Stop | Out-Null
        }
        $context = Microsoft.Graph.Authentication\Get-MgContext -ErrorAction Stop
        if (-not $context) { throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('GraphIdentityMismatch') }
        $principal = $context.Account
        $home = $context.PSObject.Properties['HomeAccountId']
        if ($home -and $home.Value) { $principal = $home.Value }
        return [AzdGui.GraphAdapter.GraphContext]::new(
            $context.ClientId, $context.TenantId, $context.Account, $principal, [NullString]::Value,
            [string[]]$context.Scopes, [string]$context.AuthType, [string]$context.ContextScope, $context.Environment)
    }.GetNewClosure())

    $transport = @{ Client = $null; Handler = $null }
    $createClient = ${function:New-GraphSdkHttpClient}
    $requestGraph = [Func[System.Net.Http.HttpRequestMessage, System.Net.Http.HttpResponseMessage]]({
        param($request)
        if ($request.RequestUri.Scheme -cne 'https' -or $request.RequestUri.Authority -cne 'graph.microsoft.com' -or $request.RequestUri.UserInfo) {
            throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('GraphIdentityMismatch')
        }
        $requestContext = Microsoft.Graph.Authentication\Get-MgRequestContext -ErrorAction Stop
        if ($requestContext.MaxRetry -ne 0 -or $requestContext.ClientTimeout -ne [TimeSpan]::FromSeconds(30)) {
            throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('GraphReadFailed')
        }
        if (-not $transport.Client) {
            $context = Microsoft.Graph.Authentication\Get-MgContext -ErrorAction Stop
            $transport.Handler = [AzdGui.GraphAdapter.GraphRequestTransport]::new()
            $transport.Client = & $createClient $context $requestContext $transport.Handler
        }
        $transport.Handler.ArmOneRequest()
        return $transport.Client.SendAsync($request, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
    }.GetNewClosure())

    $readArmSubject = if ($AzureCliPath) {
        [Func[string, string]]({
            param($subscriptionId)
            $az = $AzureCliPath
            $profile = & $az account show --subscription $subscriptionId --only-show-errors --output json 2>$null
            if ($LASTEXITCODE -ne 0) { throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('ArmReviewUnavailable') }
            $account = ($profile -join [Environment]::NewLine) | ConvertFrom-Json -ErrorAction Stop
            $active = & $az account show --only-show-errors --output json 2>$null
            if ($LASTEXITCODE -ne 0) { throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('ArmReviewUnavailable') }
            $active = ($active -join [Environment]::NewLine) | ConvertFrom-Json -ErrorAction Stop
            if ($account.id -ine $subscriptionId -or $account.tenantId -ine $binding.tenantId -or
                $active.tenantId -ine $binding.tenantId -or $active.user.type -ine 'user' -or $account.user.type -ine 'user' -or
                $account.user.name -ine $binding.account -or $active.user.name -ine $binding.account) {
                throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('ArmReviewUnavailable')
            }
            # This Azure CLI command reports the local subject of the CLI user.
            # The native reader joins it to the protected Graph PowerShell /me read.
            $subject = & $az ad signed-in-user show --query id --only-show-errors --output tsv 2>$null
            if ($LASTEXITCODE -ne 0 -or @($subject).Count -ne 1) {
                throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('ArmReviewUnavailable')
            }
            return [string]$subject
        }.GetNewClosure())
    }
    $requestArm = if ($AzureCliPath) {
        [Func[string, System.Net.Http.HttpRequestMessage, System.Net.Http.HttpResponseMessage]]({
            param($subscriptionId, $request)
            $az = $AzureCliPath
            $body = & $az rest --subscription $subscriptionId --method $request.Method.Method --uri $request.RequestUri.AbsoluteUri --resource 'https://management.azure.com/' --only-show-errors --output json 2>$null
            if ($LASTEXITCODE -ne 0) { throw [AzdGui.GraphAdapter.GraphBoundaryException]::new('ArmReviewUnavailable') }
            $response = [System.Net.Http.HttpResponseMessage]::new([System.Net.HttpStatusCode]::OK)
            $response.Content = [System.Net.Http.StringContent]::new(($body -join [Environment]::NewLine))
            return $response
        }.GetNewClosure())
    }
    return [AzdGui.GraphAdapter.Bootstrap]::Create($BindingJson, $connectOrReadContext, $requestGraph, $readArmSubject, $requestArm)
}
Export-ModuleMember -Function New-OwnedGraphSession
