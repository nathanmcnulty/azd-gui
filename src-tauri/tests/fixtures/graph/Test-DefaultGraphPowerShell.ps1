#Requires -Version 7.6
param(
    [Parameter(Mandatory)][string]$AdapterDirectory,
    [switch]$CheckInstalledSdk,
    [string]$Workspace
)

$ErrorActionPreference = 'Stop'
if (-not $Workspace) {
    $Workspace = [IO.Directory]::CreateTempSubdirectory('azd-gui-sdk-fixture-').FullName
    try {
        # Windows keeps the adapter DLL locked until the process that loaded it exits.
        $pwsh = Join-Path $PSHOME $(if ($IsWindows) { 'pwsh.exe' } else { 'pwsh' })
        $arguments = @('-NoLogo', '-NoProfile', '-NonInteractive', '-File', $PSCommandPath,
            '-AdapterDirectory', $AdapterDirectory, '-Workspace', $Workspace)
        if ($CheckInstalledSdk) { $arguments += '-CheckInstalledSdk' }
        & $pwsh @arguments
        if ($LASTEXITCODE -ne 0) { throw "Graph PowerShell fixture exited with code $LASTEXITCODE." }
    } finally {
        [IO.Directory]::Delete($Workspace, $true)
    }
    return
}
$oldModulePath = $env:PSModulePath
try {
    Copy-Item -LiteralPath (Join-Path $AdapterDirectory 'AzdGui.GraphAdapter.dll') -Destination $workspace
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../../../src/GraphAdapter.psm1') -Destination $workspace
    $adapter = Import-Module (Join-Path $workspace 'GraphAdapter.psm1') -Force -PassThru
    if ($CheckInstalledSdk) {
        Import-Module Microsoft.Graph.Authentication -MinimumVersion 2.42.0
        $connect = Get-Command Microsoft.Graph.Authentication\Connect-MgGraph
        $expected = 'TenantId', 'Scopes', 'LoginHint', 'ContextScope', 'Environment', 'NoWelcome'
        $matching = @($connect.ParameterSets | Where-Object {
            $parameterNames = $_.Parameters.Name
            @($expected | Where-Object { $_ -notin $parameterNames }).Count -eq 0
        })
        if ($matching.Count -ne 1 -or $connect.Parameters['LoginHint'].ParameterType -ne [string]) {
            throw 'The installed Graph SDK does not support the delegated sign-in parameters.'
        }
        Microsoft.Graph.Authentication\Set-MgRequestContext -MaxRetry 0 -ClientTimeout 30 | Out-Null
        $requestContext = Microsoft.Graph.Authentication\Get-MgRequestContext
        if ($requestContext.MaxRetry -ne 0 -or $requestContext.ClientTimeout -ne [TimeSpan]::FromSeconds(30)) {
            throw 'The installed Graph SDK did not apply the request settings.'
        }
        $contextType = $connect.ImplementingType.Assembly.GetExportedTypes() |
            Where-Object FullName -CEQ 'Microsoft.Graph.PowerShell.Authentication.AuthContext'
        $context = [Activator]::CreateInstance($contextType)
        # Construct the public SDK client without supplying a credential or sending HTTP.
        $context.AuthType = 'UserProvidedAccessToken'
        $context.Scopes = @('User.Read')
        $client = & $adapter {
            param($auth, $request)
            New-GraphSdkHttpClient $auth $request ([AzdGui.GraphAdapter.GraphRequestTransport]::new())
        } $context $requestContext
        $client.Dispose()
        "Verified actual Graph PowerShell $($connect.Module.Version) cmdlet parameters, request settings and public client factory."
        return
    }

    # Exercise loading with only a newer version installed.
    $moduleDirectory = Join-Path $workspace 'Microsoft.Graph.Authentication/2.43.0'
    $null = New-Item -Path $moduleDirectory -ItemType Directory -Force
    New-ModuleManifest -Path (Join-Path $moduleDirectory 'Microsoft.Graph.Authentication.psd1') -ModuleVersion '2.43.0' -RootModule 'Fixture.psm1'
    @'
function Connect-MgGraph {
    [CmdletBinding()]
    param($TenantId, $Scopes, $LoginHint, $ContextScope, $Environment, [switch]$NoWelcome)
    if ($TenantId -cne '11111111-1111-4111-8111-111111111111' -or $LoginHint -cne 'operator@example.test' -or
        $ContextScope -cne 'Process' -or $Environment -cne 'Global' -or
        ($Scopes -join ',') -cnotin @('User.Read', 'Application.Read.All,User.Read')) {
        throw 'Unexpected SDK sign-in selection.'
    }
    $global:FixtureGraph.Connects++
    $global:FixtureGraph.Context = [pscustomobject]@{
        TenantId = $TenantId; Scopes = $Scopes; Account = $LoginHint; AuthType = 'Delegated'
        ContextScope = $ContextScope; Environment = $Environment; ClientId = '14d82eec-204b-4c2f-b7e8-296a70dab67e'
        HomeAccountId = 'fixture.home'
    }
}
function Get-MgContext { [CmdletBinding()]param() $global:FixtureGraph.Context }
function Set-MgRequestContext {
    [CmdletBinding()]param([int]$MaxRetry, [int]$ClientTimeout)
    $global:FixtureGraph.Settings = @{ MaxRetry = $MaxRetry; ClientTimeout = [TimeSpan]::FromSeconds($ClientTimeout) }
}
function Get-MgRequestContext { [CmdletBinding()]param() $global:FixtureGraph.Settings }
Export-ModuleMember -Function '*-Mg*'
'@ | Set-Content -LiteralPath (Join-Path $moduleDirectory 'Fixture.psm1')
    $env:PSModulePath = $workspace
    $global:FixtureGraph = @{ Connects = 0; Settings = $null; Context = $null }
    Add-Type -TypeDefinition @'
using System;
using System.Net;
using System.Net.Http;
using System.Threading;
using System.Threading.Tasks;

public sealed class FixtureGraphHandler : HttpMessageHandler
{
    public static int Reads { get; private set; }

    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
    {
        if (request.Method != HttpMethod.Get || request.RequestUri.AbsoluteUri != "https://graph.microsoft.com/v1.0/me?$select=id")
            throw new InvalidOperationException("Unexpected SDK read.");
        Reads++;
        return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
        {
            RequestMessage = request,
            Content = new StringContent("{\"id\":\"22222222-2222-4222-8222-222222222222\"}")
        });
    }
}
'@
    & $adapter {
        function script:New-GraphSdkHttpClient($Context, $RequestContext, $Handler) {
            [Net.Http.HttpClient]::new([FixtureGraphHandler]::new())
        }
    }

    $binding = @{
        RequirementsDigest = 'a' * 64; Account = 'operator@example.test'
        TenantId = '11111111-1111-4111-8111-111111111111'; ClientId = '14d82eec-204b-4c2f-b7e8-296a70dab67e'
        Resource = 'https://graph.microsoft.com'; Scopes = @('User.Read'); ProbeUri = 'https://graph.microsoft.com/v1.0/me?$select=id'
    } | ConvertTo-Json -Compress
    $owned = New-OwnedGraphSession -BindingJson $binding
    try {
        if ($global:FixtureGraph.Connects -ne 0) { throw 'Worker connected before approval.' }
        $owned.Authenticate()
        $owned.Probe()
        $evidence = $owned.EvidenceJson() | ConvertFrom-Json
        if ($global:FixtureGraph.Connects -ne 1 -or [FixtureGraphHandler]::Reads -ne 1 -or
            $global:FixtureGraph.Settings.MaxRetry -ne 0 -or $evidence.Account -cne 'operator@example.test') {
            throw 'The fresh default SDK session did not verify exactly one registered read.'
        }
        $global:FixtureGraph.Context.Account = 'foreign@example.test'
        try {
            $owned.Probe()
            throw 'A changed SDK account was accepted.'
        } catch {
            if ($_.Exception.GetBaseException().Message -cne 'GraphIdentityMismatch') { throw }
        }
        if ([FixtureGraphHandler]::Reads -ne 1) { throw 'An identity mismatch dispatched a Graph request.' }
    } finally { $owned.Dispose() }

    $fakeAz = Join-Path $workspace 'az.ps1'
    $subscription = '33333333-3333-4333-8333-333333333333'
    $global:FixtureAz = @{ Subject = '22222222-2222-4222-8222-222222222222'; ArmReads = 0 }
    @'
switch ($args -join ' ') {
    'account show --subscription 33333333-3333-4333-8333-333333333333 --only-show-errors --output json' {
        '{"id":"33333333-3333-4333-8333-333333333333","tenantId":"11111111-1111-4111-8111-111111111111","user":{"type":"user","name":"operator@example.test"}}'
    }
    'account show --only-show-errors --output json' {
        '{"id":"33333333-3333-4333-8333-333333333333","tenantId":"11111111-1111-4111-8111-111111111111","user":{"type":"user","name":"operator@example.test"}}'
    }
    'ad signed-in-user show --query id --only-show-errors --output tsv' {
        $global:FixtureAz.Subject
    }
    'rest --subscription 33333333-3333-4333-8333-333333333333 --method GET --uri https://management.azure.com/subscriptions/33333333-3333-4333-8333-333333333333?api-version=2022-12-01 --resource https://management.azure.com/ --only-show-errors --output json' {
        $global:FixtureAz.ArmReads++
        '{"subscriptionId":"33333333-3333-4333-8333-333333333333","tenantId":"11111111-1111-4111-8111-111111111111","state":"Enabled"}'
    }
    default { throw 'Unexpected Azure CLI invocation.' }
}
exit 0
'@ | Set-Content -LiteralPath $fakeAz
    $saved = $binding | ConvertFrom-Json -AsHashtable
    $saved.Scopes = @('Application.Read.All', 'User.Read')
    $saved.SavedReview = $true
    $owned = New-OwnedGraphSession -BindingJson ($saved | ConvertTo-Json -Compress) -AzureCliPath $fakeAz
    try {
        $owned.Authenticate()
        $owned.Probe()
        $arm = $owned.ReadPriorArmJson($subscription, 'fixture-group', 'fixture-deployment', '', 'subscription') | ConvertFrom-Json
        if ($arm.subscriptionId -cne $subscription -or $global:FixtureAz.ArmReads -ne 1) {
            throw 'The saved project did not read ARM with the verified Graph and CLI operator.'
        }
        $global:FixtureAz.Subject = '44444444-4444-4444-8444-444444444444'
        try {
            $null = $owned.ReadPriorArmJson($subscription, 'fixture-group', 'fixture-deployment', '', 'subscription')
            throw 'A mismatched Azure CLI subject was accepted.'
        } catch {
            if ($_.Exception.GetBaseException().Message -cne 'ArmReviewUnavailable') { throw }
        }
        if ($global:FixtureAz.ArmReads -ne 1) { throw 'A CLI subject mismatch dispatched an ARM request.' }
    } finally { $owned.Dispose() }
    'Verified fresh and saved-project Graph PowerShell sessions with no client input and a bound Azure CLI operator.'
} finally {
    $env:PSModulePath = $oldModulePath
}
