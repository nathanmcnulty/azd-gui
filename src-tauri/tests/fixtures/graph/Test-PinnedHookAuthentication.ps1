#Requires -Version 7.6
# Called by the native parity test with a fresh staged copy of the measured pin.
param(
    [Parameter(Mandatory)] [string] $Stage,
    [Parameter(Mandatory)] [string] $Scratch,
    [Parameter(Mandatory)] [string] $Responses,
    [switch] $NativeWrapperTrial
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$modules = Join-Path $Scratch 'modules'
$fakeSdk = Join-Path $modules 'Microsoft.Graph.Authentication/2.42.0'
New-Item -ItemType Directory -Path $fakeSdk -Force | Out-Null
New-ModuleManifest -Path (Join-Path $fakeSdk 'Microsoft.Graph.Authentication.psd1') `
    -RootModule 'Microsoft.Graph.Authentication.psm1' -ModuleVersion '2.42.0'
@'
function Get-MgEnvironment { [pscustomobject] @{ Name = 'Global' } }
function Get-MgContext { $global:FakeGraphContext }
function Connect-MgGraph {
    $global:GraphConnectAttempts++
    throw 'Graph SDK connect tripwire.'
}
function Invoke-MgGraphRequest {
    $global:GraphRequests++
    throw 'Ambient Graph request tripwire.'
}
Export-ModuleMember -Function Get-MgEnvironment, Get-MgContext, Connect-MgGraph, Invoke-MgGraphRequest
'@ | Set-Content -LiteralPath (Join-Path $fakeSdk 'Microsoft.Graph.Authentication.psm1')
$env:PSModulePath = $modules
$global:TenantId = '11111111-1111-4111-8111-111111111111'
$global:SubscriptionId = '22222222-2222-4222-8222-222222222222'
$global:GraphConnectAttempts = 0
$global:GraphRequests = 0
$global:FakeGraphContext = $null
$global:CliCalls = [Collections.Generic.List[string]]::new()
$global:AllowFakeAccount = $false
$global:AzdReads = 0
$env:AZURE_ENV_NAME = 'pinned-hook'
$env:AZD_NON_INTERACTIVE = 'true'
$global:ExpectedAzdArguments = @('-C', (Get-Item -LiteralPath $Stage).FullName, 'env', 'get-values', '-e', $env:AZURE_ENV_NAME, '--no-prompt')

function global:azd {
    if ($args.Count -ne $global:ExpectedAzdArguments.Count -or
        ($args -join [char]0) -cne ($global:ExpectedAzdArguments -join [char]0)) {
        throw 'Unexpected azd invocation.'
    }
    $global:AzdReads++
    $global:LASTEXITCODE = 0
    "AZURE_SUBSCRIPTION_ID=$global:SubscriptionId"
}

function Assert-Failure([scriptblock] $Action, [string] $Message) {
    $caught = $null
    try { & $Action } catch { $caught = $_ }
    if (-not $caught -or $caught.Exception.Message -notlike $Message) {
        throw "Unexpected result. Expected '$Message', got '$caught'."
    }
}

Get-ChildItem Env:AZD_PIM_* | Remove-Item
$env:AZD_PIM_ENABLE_SESSION_REVOCATION = 'true'
$sdkClient = '14d82eec-204b-4c2f-b7e8-296a70dab67e'
$preHook = Join-Path $Stage 'scripts/Pre-Provision.ps1'
$postHook = Join-Path $Stage 'scripts/Post-Provision.ps1'
$nativeHook = Join-Path $Stage 'scripts/Post-Provision.Native.ps1'
$optional = Join-Path $Stage 'scripts/AzdPim.Optional.psm1'

$revocationScopes = @(
    'Application.ReadWrite.All', 'AppRoleAssignment.ReadWrite.All', 'AuthenticationContext.ReadWrite.All',
    'Policy.Read.All', 'Policy.ReadWrite.ConditionalAccess', 'PrivilegedAccess-CustomExt.ReadWrite.All',
    'RoleManagement.Read.Directory', 'RoleManagementPolicy.ReadWrite.Directory'
)

# Even a matching delegated context cannot replace the hard CLI prerequisite.
$global:FakeGraphContext = [pscustomobject] @{
    TenantId = $TenantId; ClientId = $sdkClient; Account = 'operator@example.test'; Environment = 'Global'
    AuthType = 'Delegated'; ContextScope = 'Process'; Scopes = $revocationScopes
}
$global:ExpectedAccountCommand = "account show --subscription $SubscriptionId --output json"
$readScopes = @('AuthenticationContext.Read.All', 'Policy.Read.All', 'RoleManagement.Read.Directory', 'RoleManagementPolicy.Read.Directory')
$resourceScopes = ($readScopes | ForEach-Object { "https://graph.microsoft.com/$_" }) -join ' '
$global:ExpectedTokenCommand = "account get-access-token --subscription $SubscriptionId --scope $resourceScopes --query accessToken --output tsv --only-show-errors"
$global:NativeTrialMarker = $null
if (-not $NativeWrapperTrial) {
    foreach ($hook in @($preHook, $postHook)) {
        Assert-Failure { & $hook } 'Azure CLI (az) was not found on PATH.'
    }
}

function global:az {
    $command = $args -join ' '
    $global:CliCalls.Add($command)
    if ($command -ceq $global:ExpectedAccountCommand -and $global:AllowFakeAccount) {
        $global:LASTEXITCODE = 0
        return '{"tenantId":"11111111-1111-4111-8111-111111111111","user":{"type":"user","name":"operator@example.test"}}'
    }
    if ($command -ceq $global:ExpectedTokenCommand -and $global:AllowFakeAccount) {
        $global:LASTEXITCODE = 1
        return
    }
    if ($global:NativeTrialMarker) {
        Set-Content -LiteralPath $global:NativeTrialMarker -Value $command
    }
    throw 'Azure CLI credential tripwire.'
}

if ($NativeWrapperTrial) {
    $global:NativeTrialMarker = Join-Path $Scratch 'wrapper-cli-attempt'
    & $nativeHook
    if ($LASTEXITCODE -ne 1 -or $AzdReads -ne 1 -or $GraphConnectAttempts -ne 0 -or $GraphRequests -ne 0) {
        throw 'The native wrapper did not reject the ambient CLI attempt in isolation.'
    }
    exit $LASTEXITCODE
}

$global:AllowFakeAccount = $true
$global:FakeGraphContext.Scopes = @('User.Read')
foreach ($hook in @($preHook, $postHook)) {
    Assert-Failure { & $hook } 'Azure CLI could not acquire the required delegated Microsoft Graph scopes silently*'
}
$global:FakeGraphContext = $null
$expectedCliCalls = @($ExpectedAccountCommand, $ExpectedTokenCommand, $ExpectedAccountCommand, $ExpectedTokenCommand)
if ($AzdReads -ne 4 -or $GraphConnectAttempts -ne 0 -or $GraphRequests -ne 0 -or
    ($CliCalls -join [char]0) -cne ($expectedCliCalls -join [char]0)) {
    throw 'Expected each hook to read the selected azd environment and stop after its read-only CLI token request failed.'
}
$optionalModule = Import-Module $optional -Force -PassThru
Assert-Failure { & $optionalModule { Invoke-AzdPimAzRest -Method GET -Uri 'https://management.azure.com/subscriptions/22222222-2222-4222-8222-222222222222/resourceGroups/fixture?api-version=2025-04-01' } } `
    'Azure CLI credential tripwire.'
if ($CliCalls.Count -ne 5 -or $CliCalls[4] -cne 'rest --method GET --url https://management.azure.com/subscriptions/22222222-2222-4222-8222-222222222222/resourceGroups/fixture?api-version=2025-04-01 --subscription 22222222-2222-4222-8222-222222222222 --resource https://management.azure.com/ --only-show-errors --output json') {
    throw 'The pinned optional ARM credential source changed.'
}

Import-Module (Join-Path $Stage 'scripts/AzdPim.Common.psm1') -Force
Import-Module (Join-Path $Stage 'scripts/AzdPim.Graph.psm1') -Force
$config = Get-AzdPimConfiguration
$reader = [pscustomobject] @{
    TenantId = $TenantId
    Responses = Get-Content -Raw -LiteralPath $Responses | ConvertFrom-Json -AsHashtable
    Requests = [Collections.Generic.List[string]]::new()
    Fail = $false
}
$reader | Add-Member ScriptMethod ReadPimJson {
    param([string] $Uri)
    $this.Requests.Add($Uri)
    if ($this.Fail) { throw 'Owned reader tripwire.' }
    if (-not $this.Responses.Contains($Uri)) { throw 'Unexpected owned reader route.' }
    $this.Responses[$Uri] | ConvertTo-Json -Depth 20 -Compress
}
Assert-Failure { New-AzdPimReadPlan -Configuration $config -ReadContext $reader } 'The owned-reader plan supports only plan mode*'
if ($reader.Requests.Count -ne 0) { throw 'An unsupported revocation plan dispatched an owned read.' }
$config.EnableSessionRevocation = $false
$config.PrivilegedRoleIds = @('33333333-3333-4333-8333-333333333333')
$reader.Fail = $true
Assert-Failure { New-AzdPimReadPlan -Configuration $config -ReadContext $reader } '*Owned reader tripwire.*'
if ($reader.Requests.Count -ne 1 -or $GraphRequests -ne 0) { throw 'The rejected owned read was retried or fell back.' }
$reader.Fail = $false
$reader.Requests.Clear()
$plan = New-AzdPimReadPlan -Configuration $config -ReadContext $reader
if ($plan.tenantId -ne $TenantId -or @($plan.tiers.privileged.roles).Count -ne 1 -or
    $reader.Requests.Count -lt 4 -or $GraphRequests -ne 0 -or $GraphConnectAttempts -ne 0 -or $AzdReads -ne 4 -or $CliCalls.Count -ne 5 -or
    (Test-Path -LiteralPath (Join-Path $Stage 'reports'))) {
    throw 'The owned reader did not produce the expected plan in isolation.'
}
'Pinned hook authentication parity passed.'
