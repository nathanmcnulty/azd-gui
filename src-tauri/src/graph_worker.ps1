param([string] $AdapterModule = (Join-Path $PSScriptRoot 'GraphAdapter.psm1'), [string]$AzureCliPath)
# One credential and its protected reads live in this PowerShell process.
# Tokens stay inside the worker. Only registered RPC results cross stdout.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$binding = $null
$session = $null
$owned = $null
$sequence = 0
$connected = $false
. (Join-Path $PSScriptRoot 'pim_pilot.ps1')

function Get-PimPlannerFailureCode {
    param([System.Management.Automation.ErrorRecord] $Record)

    $fallback = 'PimPlannerRejectedConfiguration'
    try {
        $planner = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot 'AzdPim.Graph.psm1'))
        $lineNumber = $Record.InvocationInfo.ScriptLineNumber
        $fromPlanner = -not [string]::IsNullOrEmpty($Record.InvocationInfo.ScriptName) -and
            [IO.Path]::GetFullPath($Record.InvocationInfo.ScriptName) -ceq $planner
        # PowerShell locates some multiline-expression errors at a caller even
        # when that caller is inside the same module. Prefer only the first
        # engine-generated frame for these fixed functions and exact path.
        if ($Record.Exception -is [System.Management.Automation.PropertyNotFoundException]) {
            $frame = '\Aat (?:Resolve-AzdPimContext|Get-AzdPimReferencedContextIds|New-AzdPimPlan), ' + [regex]::Escape($planner) + ': line (?<line>[0-9]+)(?:\r?\n|\z)'
            $match = [regex]::Match([string]$Record.ScriptStackTrace, $frame)
            if ($match.Success) {
                $lineNumber = [int]$match.Groups['line'].Value
                $fromPlanner = $true
            }
        }
        if (-not $fromPlanner) { return $fallback }
        # Locations identify explicit throws in the exact embedded planner, not
        # tenant-controlled names, IDs or exception text. A changed pin must be
        # reviewed with this map; otherwise diagnostics remain safely generic.
        if ((Get-FileHash -LiteralPath $planner -Algorithm SHA256).Hash -ine '54619ebe8e5c0d443b332eb8ecdf2213ae0a59a955d9fd8bceb109a688bb0bfd') { return $fallback }
        if ($Record.Exception -is [System.Management.Automation.PropertyNotFoundException]) {
            switch ($lineNumber) {
                { $_ -in @(344, 345, 346) } { return 'PimRoleReferenceDataInvalid' }
                { $_ -in @(607, 613, 622) } { return 'PimContextIdentityDataInvalid' }
                { $_ -in @(623, 624, 625, 626, 627) } { return 'PimContextSlotDataInvalid' }
                { $_ -in @(915, 916, 917, 918, 919, 920, 921, 922, 923) } { return 'PimRolePolicyDataInvalid' }
            }
            return 'PimPlannerPolicyDataInvalid'
        }
        switch ($lineNumber) {
            609 { return 'PimContextDuplicateNames' }
            613 { return 'PimContextAlreadyExists' }
            634 { return 'PimContextSlotsFull' }
            794 { return 'PimConditionalAccessDuplicateNames' }
            808 { return 'PimConditionalAccessCreatePending' }
            812 { return 'PimConditionalAccessAlreadyExists' }
            925 { return 'PimRoleContextConflict' }
            { $_ -in @(319, 325, 329, 334, 338) } { return 'PimConditionalAccessReferenceDataInvalid' }
            { $_ -in @(916, 918, 920, 922) } { return 'PimRolePolicyDataInvalid' }
            { $_ -in @(234, 239, 244, 656) } {
                return 'PimPlannerPolicyDataInvalid'
            }
        }
    } catch {
        # Diagnostic lookup can never export a path/error or replace the actual
        # Graph SDK classification performed by the caller below.
    }
    return $fallback
}

try {
    Import-Module $AdapterModule -ErrorAction Stop
    while ($null -ne ($line = [Console]::ReadLine())) {
        $request = $null
        $plan = $null
        $applicationRead = $null
        $armRead = $null
        try {
            if ($line.Length -gt 65536) { throw 'Oversized request.' }
            $request = $line | ConvertFrom-Json -Depth 16
            if ($request.sequence -ne ($sequence + 1)) { throw 'Stale sequence.' }
            $sequence = $request.sequence
            if ($request.action -eq 'initialize') {
                if ($null -ne $binding) { throw 'Fresh process required.' }
                $binding = $request.binding
                $session = [string]$request.sessionId
                $sessionOptions = @{ BindingJson = ($binding | ConvertTo-Json -Depth 12 -Compress) }
                if ($AzureCliPath) { $sessionOptions.AzureCliPath = $AzureCliPath }
                $owned = New-OwnedGraphSession @sessionOptions
            }
            elseif ($null -eq $binding -or $request.sessionId -cne $session -or
                $request.requirementsDigest -cne $binding.requirementsDigest) { throw 'Session binding mismatch.' }
            elseif ($request.action -eq 'authenticate') {
                if ($connected -or $request.allowInteractive -ne $true) { throw 'Explicit sign-in approval required.' }
                $owned.Authenticate()
                $connected = $true
            }
            elseif ($request.action -eq 'probe') {
                if (-not $connected) { throw 'No owned authenticated session.' }
                if ($binding.PSObject.Properties['purpose'] -and $binding.purpose -cin @('pimPlan', 'pimPilot')) { $owned.BeginPimPlanAudit($session, [long]$sequence) }
                $owned.Probe()
            }
            elseif ($request.action -ceq 'applicationRead') {
                if (-not $connected -or $request.allowInteractive -ne $false) { throw 'Existing verified session required.' }
                $parameters = $request.parameters
                $names = @($parameters.PSObject.Properties.Name)
                if ($names.Count -ne 3 -or 'tenantId' -cnotin $names -or 'operatorFingerprint' -cnotin $names -or 'objectId' -cnotin $names -or
                    $parameters.tenantId -isnot [string] -or $parameters.operatorFingerprint -isnot [string] -or $parameters.objectId -isnot [string]) {
                    throw 'Invalid application read parameters.'
                }
                $applicationRead = $owned.ReadApplicationJson($parameters.tenantId, $parameters.operatorFingerprint, $parameters.objectId) | ConvertFrom-Json -Depth 4
            }
            elseif ($request.action -ceq 'priorArmRead') {
                if (-not $connected -or $request.allowInteractive -ne $false) { throw 'Existing verified session required.' }
                $parameters = $request.parameters
                $keys = @('subscription', 'group', 'deployment', 'workflow', 'operation')
                if (@($parameters.PSObject.Properties).Count -ne $keys.Count) { throw 'Invalid ARM read parameters.' }
                foreach ($key in $keys) {
                    if ($parameters.PSObject.Properties[$key].Value -isnot [string]) { throw 'Invalid ARM read parameters.' }
                }
                $armRead = $owned.ReadPriorArmJson($parameters.subscription, $parameters.group, $parameters.deployment, $parameters.workflow, $parameters.operation)
            }
            elseif ($request.action -eq 'pimRoles') {
                if (-not $connected -or $binding.purpose -cne 'pimPlan') { throw 'No owned PIM session.' }
                $owned.BeginPimPlanAudit($session, [long]$sequence)
                $plan = @($owned.ReadRoleCatalogJson() | ConvertFrom-Json -Depth 12)
            }
            elseif ($request.action -eq 'pimPlan') {
                if (-not $connected) { throw 'No owned authenticated session.' }
                $requiredScopes = @('AuthenticationContext.Read.All', 'Policy.Read.All', 'RoleManagement.Read.Directory', 'RoleManagementPolicy.Read.Directory')
                if ($binding.purpose -cne 'pimPlan') { throw 'PIM session purpose required.' }
                if ((($binding.scopes | Sort-Object) -join ',') -cne ($requiredScopes -join ',')) { throw 'PIM read-only scope contract mismatch.' }
                # These modules are embedded from the pinned public template by
                # the native host. No renderer-selected script or hook is run.
                Import-Module (Join-Path $PSScriptRoot 'AzdPim.Common.psm1') -Force
                Import-Module (Join-Path $PSScriptRoot 'AzdPim.Graph.psm1') -Force
                Get-ChildItem Env:AZD_PIM_* | Remove-Item
                $configuration = Get-AzdPimConfiguration
                $previewExistingObjects = $false
                foreach ($property in $request.parameters.PSObject.Properties) {
                    if ($property.Name -ceq 'previewExistingObjects') {
                        if ($property.Value -isnot [bool]) { throw 'PIM existing-object preview requires a boolean.' }
                        $previewExistingObjects = $property.Value
                        continue
                    }
                    if ($property.Name -notin @('privilegedRoleIds', 'lessPrivilegedRoleIds', 'privilegedAuthenticationProfile', 'lessPrivilegedAuthenticationProfile', 'privilegedDeviceRequirement', 'lessPrivilegedDeviceRequirement')) { throw 'Unsupported PIM configuration.' }
                    $configuration.($property.Name) = $property.Value
                }
                # These flags affect proposals only: the pinned read-only entry
                # point enforces plan mode, null state and the owned GET reader.
                $configuration.AdoptExisting = $previewExistingObjects
                $configuration.AdoptRoleContexts = $previewExistingObjects
                $owned.BeginPimPlanAudit($session, [long]$sequence)
                $plan = New-AzdPimReadPlan -Configuration $configuration -ReadContext $owned
                $plan | Add-Member NoteProperty previewExistingObjects $previewExistingObjects
                $plan | Add-Member NoteProperty ownershipReviewRequired $true
                $plan | Add-Member NoteProperty ownershipEstablished $false
                $plan | Add-Member NoteProperty executionAuthorized $false
                $planJson = $plan | ConvertTo-Json -Depth 100 -Compress
                if ([Text.Encoding]::UTF8.GetByteCount($planJson) -gt 8MB) { throw 'PIM plan artifact exceeds limit.' }
            }
            elseif ($request.action -in @('pimPilotReview', 'pimPilotApply')) {
                $plan = Invoke-PilotOperation -Parameters $request.parameters -Apply ($request.action -eq 'pimPilotApply')
            }
            elseif ($request.action -eq 'dispose') { break }
            else { throw 'Unsupported Graph operation.' }
            $evidence = if ($connected) { $owned.EvidenceJson() | ConvertFrom-Json -Depth 12 } else { $null }
            $reply = [ordered]@{ sequence=$sequence; sessionId=$session; requirementsDigest=$binding.requirementsDigest; processId=$PID; action=[string]$request.action; ok=$true; evidence=$evidence }
            if ($null -ne $plan) { $reply.pimPlan = $plan }
            if ($null -ne $applicationRead) { $reply.applicationRead = $applicationRead }
            if ($null -ne $armRead) { $reply.armRead = $armRead }
            [Console]::Out.WriteLine('AZD_GRAPH_RPC:' + ($reply | ConvertTo-Json -Depth 100 -Compress))
            [Console]::Out.Flush()
        }
        catch {
            # Never serialize raw SDK errors or HTTP error bodies.
            $code = if ($request -and $request.action -eq 'authenticate') { 'GraphAuthenticationFailed' } elseif ($request -and $request.action -ceq 'applicationRead') { 'ApplicationReadRejected' } elseif ($request -and $request.action -eq 'pimPlan') { 'PimPlannerRejectedConfiguration' } else { 'PimReadFailed' }
            if ($request -and $request.action -in @('pimPlan', 'pimPilotReview', 'pimPilotApply')) { $code = Get-PimPlannerFailureCode -Record $_ }
            $exception = $_.Exception
            for ($depth = 0; $null -ne $exception -and $depth -lt 8; $depth++) {
                if ($exception -is [AzdGui.GraphAdapter.GraphBoundaryException]) {
                    if ($exception.Code -in @('GraphInteractionRequired', 'GraphReadDenied', 'GraphReadBadRequest', 'GraphReadNotFound', 'GraphReadThrottled', 'GraphDelegatedScopeMissing', 'GraphIdentityMismatch', 'GraphIdentityOrGrantsChanged', 'ApplicationReadUnavailable', 'PimVerificationBudgetExceeded', 'PimReadBudgetOrSessionRejected', 'PimResponseLimitExceeded', 'GraphRedirectRejected', 'GraphReadFailed')) { $code = $exception.Code }
                    elseif ($request.action -cne 'applicationRead') { $code = 'PimReadFailed' }
                    break
                }
                if ($exception -is [System.Text.Json.JsonException] -or $exception -is [System.OperationCanceledException]) { if ($request.action -cne 'applicationRead') { $code = 'PimReadFailed' }; break }
                if ($exception.GetType().FullName -in @('Microsoft.Identity.Client.MsalUiRequiredException', 'Azure.Identity.AuthenticationRequiredException')) { $code = 'GraphInteractionRequired'; break }
                if ($exception.GetType().FullName -in @('Microsoft.Identity.Client.MsalException', 'Azure.Identity.AuthenticationFailedException')) { if ($request.action -ne 'authenticate') { $code = 'GraphTokenRefreshFailed' }; break }
                if ($exception.GetType().FullName -eq 'System.Net.Http.HttpRequestException') { $code = 'GraphReadFailed'; break }
                $exception = $exception.InnerException
            }
            $reply = [ordered]@{ sequence=$sequence; sessionId=$session; requirementsDigest=if($binding){$binding.requirementsDigest}else{''}; processId=$PID; action=if($request){[string]$request.action}else{''}; ok=$false; evidence=$null }
            $reply.errorCode = if ($request -and $request.action -ceq 'priorArmRead') { 'ArmReviewUnavailable' } else { $code }
            [Console]::Out.WriteLine('AZD_GRAPH_RPC:' + ($reply | ConvertTo-Json -Depth 12 -Compress))
            [Console]::Out.Flush()
            exit 1
        }
    }
}
finally {
    if ($null -ne $pilotLock) { $pilotLock.Dispose() }
    if ($null -ne $owned) { $owned.Dispose() }
    $owned = $null
    $binding = $null
    $session = $null
    $connected = $false
}
