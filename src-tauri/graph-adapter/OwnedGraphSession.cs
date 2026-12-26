using System.Net;
using System.Net.Http.Headers;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using System.Text.Json;
using System.Security.Cryptography;
using System.Text;
using Microsoft.Identity.Client;

[assembly: InternalsVisibleTo("AzdGui.GraphAdapter.Tests")]
namespace AzdGui.GraphAdapter;

public static class Bootstrap
{
    public static void LoadDependencies(string directory)
    {
        var root = Path.GetFullPath(directory);
        AssemblyLoadContext.Default.Resolving += (_, name) =>
        {
            var file = Path.Combine(root, name.Name + ".dll");
            return File.Exists(file) ? AssemblyLoadContext.Default.LoadFromAssemblyPath(file) : null;
        };
    }

    public static OwnedGraphSession Create(string bindingJson) => new(
        JsonSerializer.Deserialize<SessionOptions>(bindingJson, JsonOptions) ?? throw new InvalidOperationException("Graph binding absent."));

    internal static readonly JsonSerializerOptions JsonOptions = new() { PropertyNamingPolicy = JsonNamingPolicy.CamelCase, PropertyNameCaseInsensitive = true };
}

public sealed record SessionOptions(string RequirementsDigest, string Account, string TenantId, string ClientId, string Resource, string[] Scopes, string ProbeUri, string? Purpose = null, bool SavedReview = false);
public sealed record GraphObservation(string Account, string TenantId, string ClientId, string Resource, string[] Scopes, string AuthType = "Delegated", string ContextScope = "Process", string Environment = "Global", string? PrincipalFingerprint = null, int VerificationReads = 0, int PimReadsAttempted = 0, int PimReadsCompleted = 0)
{
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public string? ReviewSubject { get; init; }
}
public sealed record PimWriteObservation(string Method, string Uri, string Outcome);

public sealed class GraphBoundaryException(string code) : InvalidOperationException(code)
{
    public string Code { get; } = code;
}

// This seam replaces public SDK/network dependencies in offline tests, while
// exercising the same result validation and protected HTTP dispatch as production.
internal interface IMsalSession
{
    string ClientId { get; }
    Task<AuthenticationResult> AuthenticateAsync(string[] scopes, string account, CancellationToken cancellation);
    Task<AuthenticationResult> RefreshAsync(string[] scopes, IAccount account, CancellationToken cancellation);
}

internal sealed class MsalSession : IMsalSession
{
    private readonly IPublicClientApplication application;
    public MsalSession(SessionOptions options)
    {
        // No broker, shared-cache registration, Graph authrecord, serializer,
        // default client, device-code method or alternate flow is installed.
        application = PublicClientApplicationBuilder.Create(options.ClientId)
            .WithAuthority(AzureCloudInstance.AzurePublic, options.TenantId)
            .WithRedirectUri("http://localhost")
            .Build();
    }
    public string ClientId => application.AppConfig.ClientId;
    public Task<AuthenticationResult> AuthenticateAsync(string[] scopes, string account, CancellationToken cancellation) =>
        // MSAL defaults to SelectAccount, which overrides the expected account's
        // browser SSO experience. Keep the hint and let the identity service use
        // its existing session; the returned identity is still checked exactly.
        application.AcquireTokenInteractive(scopes).WithLoginHint(account).WithPrompt(Prompt.NoPrompt).WithUseEmbeddedWebView(false).ExecuteAsync(cancellation);
    public Task<AuthenticationResult> RefreshAsync(string[] scopes, IAccount account, CancellationToken cancellation) =>
        application.AcquireTokenSilent(scopes, account).WithForceRefresh(true).ExecuteAsync(cancellation);
}

public sealed partial class OwnedGraphSession : IDisposable
{
    private readonly SessionOptions options;
    private readonly IMsalSession credential;
    private readonly HttpClient http;
    private readonly TimeProvider clock;
    private readonly CancellationTokenSource lifetime = new();
    private IAccount? account;
    private string? principal;
    private string? reviewSubject;
    private string[]? approvedGrants;
    private GraphObservation? observation;
    private bool disposed;
    private bool verified;
    private const string ApplicationReadScope = "Application.Read.All";
    private AuthenticationResult? applicationReadCredential;
    private readonly Dictionary<string, string> pimContinuations = new(StringComparer.Ordinal);
    private int pimReads;
    private int pimBytes;
    private int verificationReads;
    private int pimReadsAttempted;
    private int pimReadsCompleted;
    private string? auditSession;
    private long auditSequence;

    public void BeginPimPlanAudit(string sessionId, long sequence)
    {
        if (options.Purpose is not ("pimPlan" or "pimPilot") || disposed || account is null || !Guid.TryParse(sessionId, out _) || sequence < 1)
            throw new GraphBoundaryException("InvalidPimSession");
        auditSession = sessionId;
        auditSequence = sequence;
    }

    private GraphObservation Observe(string[] grants) => new(options.Account, options.TenantId, options.ClientId, options.Resource, grants,
        PrincipalFingerprint: principal is null ? null : Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(principal))).ToLowerInvariant(),
        VerificationReads: verificationReads, PimReadsAttempted: pimReadsAttempted, PimReadsCompleted: pimReadsCompleted) { ReviewSubject = reviewSubject };

    private void Progress(string kind, string[] grants)
    {
        observation = Observe(grants);
        if (auditSession is null) return;
        Console.Out.WriteLine("AZD_GRAPH_PROGRESS:" + JsonSerializer.Serialize(new {
            sequence = auditSequence, sessionId = auditSession, requirementsDigest = options.RequirementsDigest,
            processId = Environment.ProcessId, kind, evidence = observation
        }, Bootstrap.JsonOptions));
        Console.Out.Flush();
    }

    // The planner receives this reader, never the credential or an access token.
    public string TenantId => options.TenantId;

    public const string RoleDefinitionsUri = "https://graph.microsoft.com/v1.0/roleManagement/directory/roleDefinitions";

    // Stable complete metadata, joined by ID to documented beta classifications.
    // Absence from classification queries means unknown, never false.
    public string ReadRoleCatalogJson()
    {
        List<JsonElement> Collection(string initial)
        {
            var rows = new List<JsonElement>();
            var seen = new HashSet<string>(StringComparer.Ordinal);
            string? next = initial;
            while (next is not null)
            {
                if (!seen.Add(next) || seen.Count > 30) throw new GraphBoundaryException("InvalidPimResponse");
                using var page = JsonDocument.Parse(ReadPimJson(next));
                rows.AddRange(page.RootElement.GetProperty("value").EnumerateArray().Select(x => x.Clone()));
                if (rows.Count > 5000) throw new GraphBoundaryException("InvalidPimResponse");
                next = page.RootElement.TryGetProperty("@odata.nextLink", out var link) ? link.GetString() : null;
            }
            return rows;
        }
        var metadata = Collection(RoleDefinitionsUri);
        var classifications = new Dictionary<Guid, bool>();
        foreach (var privileged in new[] { true, false })
        {
            foreach (var role in Collection(privileged ? PrivilegedRoles : LessPrivilegedRoles))
            {
                if (!Guid.TryParse(role.GetProperty("id").GetString(), out var id) || id == Guid.Empty ||
                    !classifications.TryAdd(id, privileged))
                    throw new GraphBoundaryException("InvalidPimResponse");
            }
        }
        var ids = new HashSet<Guid>();
        var normalized = metadata.Select(role =>
        {
            if (!Guid.TryParse(role.GetProperty("id").GetString(), out var id) || id == Guid.Empty || !ids.Add(id))
                throw new GraphBoundaryException("InvalidPimResponse");
            var name = role.GetProperty("displayName").GetString();
            if (string.IsNullOrWhiteSpace(name) || name.Length > 1024) throw new GraphBoundaryException("InvalidPimResponse");
            bool? Flag(string key) => role.TryGetProperty(key, out var flag) && flag.ValueKind is JsonValueKind.True or JsonValueKind.False ? flag.GetBoolean() : null;
            return new { id = id.ToString(), displayName = name, isBuiltIn = Flag("isBuiltIn"), isEnabled = Flag("isEnabled"),
                isPrivileged = classifications.TryGetValue(id, out var value) ? (bool?)value : null };
        }).OrderBy(role => role.displayName, StringComparer.OrdinalIgnoreCase).ThenBy(role => role.id).ToArray();
        return JsonSerializer.Serialize(normalized);
    }

    private const string PrivilegedRoles = "https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20true";
    private const string LessPrivilegedRoles = "https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20false";

    private static readonly Dictionary<string, string> PimReads = new(StringComparer.Ordinal)
    {
        [RoleDefinitionsUri] = "RoleManagement.Read.Directory",
        [PrivilegedRoles] = "RoleManagement.Read.Directory",
        [LessPrivilegedRoles] = "RoleManagement.Read.Directory",
        ["https://graph.microsoft.com/v1.0/policies/roleManagementPolicyAssignments?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$top=999"] = "RoleManagement.Read.Directory",
        ["https://graph.microsoft.com/v1.0/policies/roleManagementPolicies?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$expand=rules&$top=999"] = "RoleManagement.Read.Directory",
        ["https://graph.microsoft.com/v1.0/identity/conditionalAccess/authenticationContextClassReferences"] = "AuthenticationContext.Read.All",
        ["https://graph.microsoft.com/beta/identity/conditionalAccess/policies?$top=999"] = "Policy.Read.All",
        ["https://graph.microsoft.com/v1.0/policies/authenticationStrengthPolicies"] = "Policy.Read.All"
    };

    private static Dictionary<string, string> Query(Uri uri)
    {
        var query = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var part in uri.Query.TrimStart('?').Split('&', StringSplitOptions.RemoveEmptyEntries))
        {
            var pair = part.Split('=', 2);
            if (pair.Length != 2 || !query.TryAdd(Uri.UnescapeDataString(pair[0]), Uri.UnescapeDataString(pair[1].Replace("+", " "))))
                throw new GraphBoundaryException("InvalidPimResponse");
        }
        return query;
    }

    private static bool SameCollectionQuery(Uri current, Uri next)
    {
        var original = Query(current);
        var continuation = Query(next);
        static bool Paging(string key) => key is "$skiptoken" or "$skip";
        return continuation.Keys.Any(Paging) &&
            original.Where(p => !Paging(p.Key)).All(p => continuation.TryGetValue(p.Key, out var value) && value == p.Value) &&
            continuation.All(p => Paging(p.Key) || original.TryGetValue(p.Key, out var value) && value == p.Value);
    }

    public string ReadPimJson(string uri)
    {
        string? body = null;
        Guard(() =>
        {
            if (options.Purpose is not ("pimPlan" or "pimPilot") || disposed || account is null || verificationReads != 1 || ++pimReads > 100)
                throw new GraphBoundaryException("PimReadBudgetOrSessionRejected");
            // Bind opaque continuations to the original registered query, including its tier.
            var initial = uri;
            if (!PimReads.ContainsKey(uri) && !pimContinuations.Remove(uri, out initial))
                throw new GraphBoundaryException("UnregisteredPimRead");
            var requiredScope = PimReads[initial];
            if (!options.Scopes.Contains(requiredScope, StringComparer.OrdinalIgnoreCase) && !(options.Purpose == "pimPilot" && requiredScope == "AuthenticationContext.Read.All" && options.Scopes.Contains("AuthenticationContext.ReadWrite.All", StringComparer.OrdinalIgnoreCase)))
                throw new GraphBoundaryException("GraphDelegatedScopeMissing");
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            timeout.CancelAfter(TimeSpan.FromSeconds(30));
            var result = credential.RefreshAsync(RequestedScopes, account, timeout.Token).GetAwaiter().GetResult();
            var grants = Validate(result);
            using var request = new HttpRequestMessage(HttpMethod.Get, uri);
            request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", result.AccessToken);
            request.Headers.CacheControl = new CacheControlHeaderValue { NoCache = true };
            pimReadsAttempted++;
            Progress("readStarted", grants);
            using var response = http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, timeout.Token).GetAwaiter().GetResult();
            RequireReadSuccess(response);
            if (response.StatusCode != HttpStatusCode.OK || response.Content.Headers.Contains("Content-Range"))
                throw new GraphBoundaryException("InvalidPimResponse");
            using var stream = response.Content.ReadAsStreamAsync(timeout.Token).GetAwaiter().GetResult();
            using var bytes = new MemoryStream();
            var buffer = new byte[8192];
            int count;
            while ((count = stream.ReadAsync(buffer, timeout.Token).AsTask().GetAwaiter().GetResult()) != 0)
            {
                pimBytes += count;
                if (bytes.Length + count > 4 * 1024 * 1024 || pimBytes > 16 * 1024 * 1024)
                    throw new GraphBoundaryException("PimResponseLimitExceeded");
                bytes.Write(buffer, 0, count);
            }
            using var json = ParsePimPage(bytes.ToArray());
            if (json.RootElement.ValueKind != JsonValueKind.Object ||
                !json.RootElement.TryGetProperty("value", out var values) || values.ValueKind != JsonValueKind.Array)
                throw new GraphBoundaryException("InvalidPimResponse");
            RequireUnambiguousPimMembers(json.RootElement, envelope: true);
            // Validate before either the picker or the pinned planner merges the two tiers.
            if (initial is PrivilegedRoles or LessPrivilegedRoles)
            {
                var expected = initial == PrivilegedRoles ? JsonValueKind.True : JsonValueKind.False;
                foreach (var role in values.EnumerateArray())
                    if (role.ValueKind != JsonValueKind.Object ||
                        !role.TryGetProperty("isPrivileged", out var flag) || flag.ValueKind != expected)
                        throw new GraphBoundaryException("InvalidPimResponse");
            }
            if (json.RootElement.TryGetProperty("@odata.nextLink", out var next))
            {
                if (next.ValueKind != JsonValueKind.String)
                    throw new GraphBoundaryException("InvalidPimResponse");
                var link = next.GetString()!;
                var current = new Uri(uri);
                if (link.Length > 8192 || !Uri.TryCreate(link, UriKind.Absolute, out var target) ||
                    target.Scheme != "https" || target.Host != "graph.microsoft.com" || target.Port != 443 ||
                    target.UserInfo.Length != 0 || target.Fragment.Length != 0 || target.AbsolutePath != current.AbsolutePath ||
                    link == uri || pimContinuations.ContainsKey(link) || !SameCollectionQuery(current, target))
                    throw new GraphBoundaryException("InvalidPimResponse");
                // Only the exact continuation returned by this protected response
                // may be used, for the same collection and permission.
                pimContinuations.Add(link, initial);
            }
            Validate(result);
            pimReadsCompleted++;
            Progress("readCompleted", grants);
            body = json.RootElement.GetRawText();
        });
        return body!;
    }

    private static JsonDocument ParsePimPage(byte[] bytes)
    {
        try { return JsonDocument.Parse(bytes); }
        catch (JsonException) { throw new GraphBoundaryException("InvalidPimResponse"); }
    }

    private static void RequireUnambiguousPimMembers(JsonElement element, bool envelope = false)
    {
        if (element.ValueKind == JsonValueKind.Array)
        {
            foreach (var item in element.EnumerateArray())
                RequireUnambiguousPimMembers(item);
        }
        else if (element.ValueKind == JsonValueKind.Object)
        {
            // The managed and PowerShell consumers can resolve casing differently.
            var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var member in element.EnumerateObject())
            {
                if (!names.Add(member.Name) || (envelope && (
                    string.Equals(member.Name, "error", StringComparison.OrdinalIgnoreCase) ||
                    (member.Name != "@odata.nextLink" &&
                     string.Equals(member.Name, "@odata.nextLink", StringComparison.OrdinalIgnoreCase)))))
                    throw new GraphBoundaryException("InvalidPimResponse");
                RequireUnambiguousPimMembers(member.Value);
            }
        }
    }

    private bool pilotWritesArmed;
    private readonly List<PimWriteObservation> pilotWriteEvidence = [];
    public string PilotWriteEvidenceJson() => JsonSerializer.Serialize(pilotWriteEvidence, Bootstrap.JsonOptions);
    public void SetPilotWritesArmed(bool armed)
    {
        if (options.Purpose != "pimPilot" || disposed) throw new GraphBoundaryException("InvalidPimSession");
        if (armed) pilotWriteEvidence.Clear();
        pilotWritesArmed = armed;
    }

    // Only the pinned engine calls this, inside the worker's consumed approval.
    // Never retry a write: response loss leaves a durable uncertain intent.
    public string RequestPimJson(string method, string uri, string? body)
    {
        if (method == "GET" && string.IsNullOrEmpty(body)) return ReadPimJson(uri);
        if (options.Purpose != "pimPilot" || !pilotWritesArmed || disposed || account is null || body is null || body.Length > 262144)
            throw new GraphBoundaryException("InvalidPimSession");
        var context = method == "PATCH" && System.Text.RegularExpressions.Regex.IsMatch(uri,
            @"\Ahttps://graph\.microsoft\.com/v1\.0/identity/conditionalAccess/authenticationContextClassReferences/c(?:[1-9]|1[0-9]|2[0-5])\z");
        var ca = (method == "POST" && uri == "https://graph.microsoft.com/beta/identity/conditionalAccess/policies") ||
            (method == "PATCH" && System.Text.RegularExpressions.Regex.IsMatch(uri,
            @"\Ahttps://graph\.microsoft\.com/beta/identity/conditionalAccess/policies/[a-fA-F0-9-]{36}\z"));
        var role = method == "PATCH" && System.Text.RegularExpressions.Regex.IsMatch(uri,
            @"\Ahttps://graph\.microsoft\.com/v1\.0/policies/roleManagementPolicies/[a-zA-Z0-9_-]{1,256}/rules/(?:AuthenticationContext_EndUser_Assignment|Enablement_EndUser_Assignment)\z");
        if (!context && !ca && !role) throw new GraphBoundaryException("UnregisteredPimWrite");
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
        timeout.CancelAfter(TimeSpan.FromSeconds(30));
        AuthenticationResult result;
        try {
            result = credential.RefreshAsync(RequestedScopes, account, timeout.Token).GetAwaiter().GetResult();
            Validate(result);
        } catch { Dispose(); throw; }
        using var request = new HttpRequestMessage(new HttpMethod(method), uri);
        request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", result.AccessToken);
        request.Content = new StringContent(body, Encoding.UTF8, "application/json");
        var index = pilotWriteEvidence.Count;
        pilotWriteEvidence.Add(new(method, uri, "verificationRequired"));
        void Outcome(string value) => pilotWriteEvidence[index] = new(method, uri, value);
        HttpResponseMessage response;
        try { response = http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, timeout.Token).GetAwaiter().GetResult(); }
        catch { Outcome("uncertain"); Dispose(); throw new GraphBoundaryException("PimWriteUncertain"); }
        using (response) {
            // A definite rejection permits the engine's legacy-MFA compensation.
            if (!response.IsSuccessStatusCode) {
                if ((int)response.StatusCode >= 500 || (int)response.StatusCode is >= 300 and < 400 || (int)response.StatusCode == 408) {
                    Outcome("uncertain"); Dispose(); throw new GraphBoundaryException("PimWriteUncertain");
                }
                Outcome("rejected");
                throw new GraphBoundaryException("PimWriteRejected");
            }
            try {
                using var stream = response.Content.ReadAsStreamAsync(timeout.Token).GetAwaiter().GetResult();
                using var bounded = new MemoryStream();
                var buffer = new byte[8192]; int count;
                while ((count = stream.ReadAsync(buffer, timeout.Token).AsTask().GetAwaiter().GetResult()) != 0) {
                    if (bounded.Length + count > 1024 * 1024) throw new GraphBoundaryException("PimResponseLimitExceeded");
                    bounded.Write(buffer, 0, count);
                }
                var bytes = bounded.ToArray();
                Validate(result);
                Outcome("confirmed");
                return bytes.Length == 0 ? "null" : Encoding.UTF8.GetString(bytes);
            } catch { Outcome("uncertain"); Dispose(); throw new GraphBoundaryException("PimWriteUncertain"); }
        }
    }

    internal OwnedGraphSession(SessionOptions options) : this(options, new MsalSession(options), new HttpClient(new SocketsHttpHandler
    {
        AllowAutoRedirect = false, UseCookies = false, ConnectTimeout = TimeSpan.FromSeconds(10)
    })) { }

    internal OwnedGraphSession(SessionOptions options, IMsalSession credential, HttpClient http, TimeProvider? clock = null)
    {
        this.options = options;
        this.credential = credential;
        this.http = http;
        this.clock = clock ?? TimeProvider.System;
        ValidateOptions();
    }

    private void ValidateOptions()
    {
        if (options.SavedReview && (options.Purpose is not null ||
            options.ProbeUri != "https://graph.microsoft.com/v1.0/me?$select=id" ||
            !options.Scopes.SequenceEqual(new[] { "Application.Read.All", "User.Read" })))
            throw new GraphBoundaryException("GraphIdentityMismatch");
        if (options.Purpose is not null && options.Purpose is not ("pimPlan" or "pimPilot")) throw new GraphBoundaryException("InvalidPimSession");
        if (options.Purpose == "pimPilot" && !options.Scopes.OrderBy(s => s).SequenceEqual(new[] {
            "AuthenticationContext.ReadWrite.All", "Policy.Read.All", "Policy.ReadWrite.ConditionalAccess", "RoleManagement.Read.Directory", "RoleManagementPolicy.ReadWrite.Directory" }.OrderBy(s => s)))
            throw new GraphBoundaryException("InvalidPimSession");
        if (options.Purpose == "pimPlan" && (options.ProbeUri != "https://graph.microsoft.com/v1.0/identity/conditionalAccess/policies?$top=1&$select=id" ||
            options.Scopes.Any(s => s is not ("AuthenticationContext.Read.All" or "Policy.Read.All" or "RoleManagement.Read.Directory"))))
            throw new GraphBoundaryException("InvalidPimSession");
        if (!Guid.TryParse(options.ClientId, out var client) || client == Guid.Empty ||
            !Guid.TryParse(options.TenantId, out var tenant) || tenant == Guid.Empty ||
            options.Resource != "https://graph.microsoft.com" || options.Scopes.Length is < 1 or > 64 ||
            options.Account.Length is < 3 or > 320 || !options.Account.Contains('@') || options.Account.Any(char.IsWhiteSpace) ||
            options.Scopes.Any(scope => scope.Length is < 1 or > 512 || scope == ".default" || !scope.All(c => char.IsAsciiLetterOrDigit(c) || "._-".Contains(c))))
            throw new InvalidOperationException("Invalid exact Graph identity/scope binding.");
        bool Has(string scope) => options.Scopes.Contains(scope, StringComparer.OrdinalIgnoreCase);
        var allowed = options.ProbeUri switch
        {
            "https://graph.microsoft.com/v1.0/organization?$select=id" => Has("Directory.Read.All") || Has("Directory.ReadWrite.All"),
            "https://graph.microsoft.com/v1.0/identity/conditionalAccess/policies?$top=1&$select=id" => Has("Policy.Read.All") || Has("Policy.ReadWrite.ConditionalAccess"),
            "https://graph.microsoft.com/v1.0/me?$select=id" => Has("User.Read"),
            _ => false
        };
        if (!allowed) throw new InvalidOperationException("No registered read covered by the requested scopes.");
    }

    private static void RequireReadSuccess(HttpResponseMessage response)
    {
        if (response.IsSuccessStatusCode) return;
        throw new GraphBoundaryException((int)response.StatusCode switch {
            400 => "GraphReadBadRequest", 401 or 403 => "GraphReadDenied",
            404 => "GraphReadNotFound", 429 => "GraphReadThrottled",
            >= 300 and < 400 => "GraphRedirectRejected", _ => "GraphReadFailed"
        });
    }

    private string[] RequestedScopes => options.Scopes.Select(scope => options.Resource + "/" + scope).ToArray();

    private string[] Validate(AuthenticationResult result)
    {
        if (disposed || !string.Equals(credential.ClientId, options.ClientId, StringComparison.OrdinalIgnoreCase) ||
            result.Account is null || !string.Equals(result.Account.Username, options.Account, StringComparison.OrdinalIgnoreCase) ||
            !(string.Equals(result.Account.Environment, "login.microsoftonline.com", StringComparison.OrdinalIgnoreCase) || string.Equals(result.Account.Environment, "login.windows.net", StringComparison.OrdinalIgnoreCase)) ||
            !string.Equals(result.TenantId, options.TenantId, StringComparison.OrdinalIgnoreCase) ||
            string.IsNullOrEmpty(result.Account.HomeAccountId?.Identifier) ||
            string.IsNullOrEmpty(result.UniqueId) ||
            result.ExpiresOn <= clock.GetUtcNow().AddSeconds(30) || string.IsNullOrEmpty(result.AccessToken) ||
            !string.Equals(result.TokenType, "Bearer", StringComparison.OrdinalIgnoreCase))
            throw new GraphBoundaryException("GraphIdentityMismatch");
        var grants = result.Scopes.Select(scope => scope.StartsWith(options.Resource + "/", StringComparison.OrdinalIgnoreCase)
            ? scope[(options.Resource.Length + 1)..] : scope).Distinct(StringComparer.OrdinalIgnoreCase).Order(StringComparer.OrdinalIgnoreCase).ToArray();
        if (grants.Any(scope => scope.Contains('/') || scope.Contains(':')) || options.Scopes.Any(scope => !grants.Contains(scope, StringComparer.OrdinalIgnoreCase)))
            throw new GraphBoundaryException("GraphDelegatedScopeMissing");
        if (principal is not null && (principal != result.Account.HomeAccountId!.Identifier + "|" + result.UniqueId || approvedGrants is null || !approvedGrants.SequenceEqual(grants, StringComparer.OrdinalIgnoreCase)))
            throw new GraphBoundaryException("GraphIdentityOrGrantsChanged");
        return grants;
    }

    private void Guard(Action operation)
    {
        try { operation(); }
        catch { Dispose(); throw; }
    }

    public void Authenticate() => Guard(() =>
    {
        if (disposed || account is not null) throw new InvalidOperationException("One explicit authentication per owned session.");
        var result = credential.AuthenticateAsync(RequestedScopes, options.Account, lifetime.Token).GetAwaiter().GetResult();
        approvedGrants = Validate(result);
        account = result.Account;
        principal = result.Account.HomeAccountId.Identifier + "|" + result.UniqueId;
        observation = Observe(approvedGrants);
    });

    // Only the existing typed-review probe contributes a tenant-local subject.
    // A successful status, account label or MSAL home identity cannot supply it.
    private string ReadReviewSubject(HttpResponseMessage response, AuthenticationResult result)
    {
        const int limit = 4096;
        if ((int)response.StatusCode != 200 || response.Content.Headers.ContentLength > limit)
            throw new GraphBoundaryException("GraphIdentityMismatch");
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
        timeout.CancelAfter(TimeSpan.FromSeconds(10));
        using var stream = response.Content.ReadAsStreamAsync(timeout.Token).GetAwaiter().GetResult();
        var bytes = new byte[limit + 1];
        int count = stream.ReadAtLeastAsync(bytes, bytes.Length, false, timeout.Token).AsTask().GetAwaiter().GetResult();
        if (count > limit) throw new GraphBoundaryException("GraphIdentityMismatch");
        using var body = JsonDocument.Parse(bytes.AsMemory(0, count), new JsonDocumentOptions { MaxDepth = 2 });
        if (body.RootElement.ValueKind != JsonValueKind.Object)
            throw new GraphBoundaryException("GraphIdentityMismatch");
        Guid id = Guid.Empty;
        bool context = false;
        foreach (var field in body.RootElement.EnumerateObject())
        {
            if (field.NameEquals("@odata.context") && !context && field.Value.ValueKind == JsonValueKind.String)
                context = true;
            else if (!field.NameEquals("id") || id != Guid.Empty || field.Value.ValueKind != JsonValueKind.String ||
                !field.Value.TryGetGuid(out id) || id == Guid.Empty)
                throw new GraphBoundaryException("GraphIdentityMismatch");
        }
        if (id == Guid.Empty || !Guid.TryParseExact(result.UniqueId, "D", out var local) || local != id)
            throw new GraphBoundaryException("GraphIdentityMismatch");
        var input = $"azd-gui:typed-review:arm-user:v1\0{Guid.Parse(options.TenantId):D}\0{id:D}";
        return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(input))).ToLowerInvariant();
    }

    public void Probe() => Guard(() =>
    {
        if (disposed || account is null) throw new InvalidOperationException("No owned authenticated credential.");
        if (options.Purpose is ("pimPlan" or "pimPilot") && verificationReads != 0) throw new GraphBoundaryException("PimVerificationBudgetExceeded");
        // Silent refresh never falls back to interaction. Validate the actual
        // result (including granted scopes), then send THIS result's token in
        // THIS process. No SDK context/client is reconstructed from shared state.
        var result = credential.RefreshAsync(RequestedScopes, account, lifetime.Token).GetAwaiter().GetResult();
        var grants = Validate(result);
        using var request = new HttpRequestMessage(HttpMethod.Get, options.ProbeUri);
        request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", result.AccessToken);
        request.Headers.CacheControl = new CacheControlHeaderValue { NoCache = true };
        verificationReads++;
        Progress("verificationStarted", grants);
        using var response = http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, lifetime.Token).GetAwaiter().GetResult();
        RequireReadSuccess(response);
        if (options.SavedReview)
        {
            var subject = ReadReviewSubject(response, result);
            if (reviewSubject is not null && reviewSubject != subject)
                throw new GraphBoundaryException("GraphIdentityMismatch");
            reviewSubject = subject;
        }
        Validate(result);
        Progress("verificationCompleted", grants);
        // Reuse only the result from the protected probe the operator already
        // requested, and only when the selected general-purpose binding
        // explicitly requested this scope. Never pull it from an SDK cache.
        applicationReadCredential = options.Purpose is null
            && options.Scopes.Contains(ApplicationReadScope, StringComparer.OrdinalIgnoreCase)
            ? result : null;
        verified = true;
    });

    public string ReadApplicationJson(string tenantId, string operatorFingerprint, string objectId)
    {
        // Keep even a maximally JSON-escaped UTF-8 body within the 64 KiB RPC frame.
        const int bodyLimit = 8192;
        string? reply = null;
        Guard(() =>
        {
            if (!verified || observation is null || options.Purpose is not null ||
                !string.Equals(tenantId, options.TenantId, StringComparison.OrdinalIgnoreCase) ||
                !string.Equals(operatorFingerprint, observation.PrincipalFingerprint, StringComparison.Ordinal) ||
                !Guid.TryParseExact(objectId, "D", out var id) || id == Guid.Empty)
                throw new GraphBoundaryException("GraphIdentityMismatch");
            if (!options.Scopes.Contains(ApplicationReadScope, StringComparer.OrdinalIgnoreCase))
                throw new GraphBoundaryException("GraphDelegatedScopeMissing");
            if (applicationReadCredential is not { } result)
                throw new GraphBoundaryException("ApplicationReadUnavailable");
            Validate(result); // Rechecks expiry, account, tenant, principal and exact grants.
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            timeout.CancelAfter(TimeSpan.FromSeconds(10));
            using var request = new HttpRequestMessage(HttpMethod.Get,
                $"https://graph.microsoft.com/v1.0/applications/{id:D}?$select=id,appId,signInAudience,identifierUris,api");
            request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", result.AccessToken);
            request.Headers.CacheControl = new CacheControlHeaderValue { NoCache = true };
            using var response = http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, timeout.Token).GetAwaiter().GetResult();
            string? body = null;
            if ((int)response.StatusCode == 200 && response.Content.Headers.ContentLength.GetValueOrDefault() <= bodyLimit)
            {
                using var stream = response.Content.ReadAsStreamAsync(timeout.Token).GetAwaiter().GetResult();
                var buffer = new byte[bodyLimit + 1];
                int length = stream.ReadAtLeastAsync(buffer, buffer.Length, false, timeout.Token).AsTask().GetAwaiter().GetResult();
                if (length <= bodyLimit)
                {
                    try { body = new UTF8Encoding(false, true).GetString(buffer, 0, length); }
                    catch (DecoderFallbackException) { /* Missing body maps to incomplete. */ }
                }
            }
            Validate(result);
            reply = JsonSerializer.Serialize(new { status = (int)response.StatusCode, body }, Bootstrap.JsonOptions);
        });
        return reply!;
    }

    // Authentication evidence contains whitelist-only metadata. PIM collection
    // JSON stays inside the worker until transformed by the pinned planner.
    public string EvidenceJson() => JsonSerializer.Serialize(observation ?? throw new InvalidOperationException("No evidence."), Bootstrap.JsonOptions);

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        applicationReadCredential = null;
        armReadCredential = null;
        lifetime.Cancel(); http.Dispose(); lifetime.Dispose();
        account = null; principal = null; approvedGrants = null; // Retain only whitelist identity/counter evidence for the terminal receipt.
        pimContinuations.Clear();
        // The owning process exits next, disposing its solely in-memory SDK cache.
    }
}
