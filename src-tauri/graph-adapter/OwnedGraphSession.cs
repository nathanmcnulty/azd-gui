using System.Net.Http.Headers;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Security.Cryptography;
using System.Text;

[assembly: InternalsVisibleTo("AzdGui.GraphAdapter.Tests")]
namespace AzdGui.GraphAdapter;

public static class Bootstrap
{
    public static OwnedGraphSession Create(string bindingJson,
        Func<bool, GraphContext> connectOrReadContext,
        Func<HttpRequestMessage, HttpResponseMessage> requestGraph,
        Func<string, string>? readArmSubject,
        Func<string, HttpRequestMessage, HttpResponseMessage>? requestArm) => new(
        JsonSerializer.Deserialize<SessionOptions>(bindingJson, JsonOptions) ?? throw new InvalidOperationException("Graph binding absent."),
        connectOrReadContext, requestGraph, readArmSubject, requestArm);

    internal static readonly JsonSerializerOptions JsonOptions = new() { PropertyNamingPolicy = JsonNamingPolicy.CamelCase, PropertyNameCaseInsensitive = true };
}

public sealed record SessionOptions(string RequirementsDigest, string Account, string TenantId, string ClientId, string Resource, string[] Scopes, string ProbeUri, string? Purpose = null, bool SavedReview = false);
public sealed record GraphObservation(string Account, string TenantId, string ClientId, string Resource, string[] Scopes, string AuthType = "Delegated", string ContextScope = "Process", string Environment = "Global", string? PrincipalFingerprint = null, int VerificationReads = 0, int PimReadsAttempted = 0, int PimReadsCompleted = 0)
{
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public string? ReviewSubject { get; init; }
}
// Installed after the SDK authentication handler. This terminal transport keeps
// authentication in the SDK and bypasses its redirect and retry middleware.
public sealed class GraphRequestTransport : DelegatingHandler
{
    private readonly HttpMessageInvoker terminal;
    private int armed;

    public GraphRequestTransport() : this(new SocketsHttpHandler
    {
        AllowAutoRedirect = false, UseCookies = false, ConnectTimeout = TimeSpan.FromSeconds(10)
    }) { }

    internal GraphRequestTransport(HttpMessageHandler terminal) => this.terminal = new(terminal);

    public void ArmOneRequest() => Interlocked.Exchange(ref armed, 1);

    protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
    {
        if (Interlocked.Exchange(ref armed, 0) != 1 || request.RequestUri is not { } uri || uri.Scheme != "https" ||
            uri.Authority != "graph.microsoft.com" || uri.UserInfo.Length != 0 ||
            request.Method.Method is not ("GET" or "POST" or "PATCH") || request.Method == HttpMethod.Get && request.Content is not null)
            throw new GraphBoundaryException("GraphIdentityMismatch");

        var response = await terminal.SendAsync(request, cancellationToken).ConfigureAwait(false);
        if (response.StatusCode != System.Net.HttpStatusCode.Unauthorized)
            return response;

        // A CAE challenge must not replay a request above this handler.
        response.Dispose();
        throw new GraphBoundaryException(request.Method == HttpMethod.Get ? "GraphReadDenied" : "PimWriteRejected");
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing) terminal.Dispose();
        base.Dispose(disposing);
    }
}

public sealed record PimWriteObservation(string Method, string Uri, string Outcome);

public sealed class GraphBoundaryException(string code) : InvalidOperationException(code)
{
    public string Code { get; } = code;
}

// Graph PowerShell supplies the delegated context and token in the same worker.
public sealed record GraphContext(
    string ClientId, string TenantId,
    string Account, string Principal, string? Subject, string[] Scopes,
    string AuthType, string ContextScope, string Environment);

public sealed partial class OwnedGraphSession : IDisposable
{
    private readonly SessionOptions options;
    private readonly Func<bool, GraphContext> connectOrReadContext;
    private readonly Func<HttpRequestMessage, HttpResponseMessage> requestGraph;
    private readonly Func<string, string>? readArmSubject;
    private readonly Func<string, HttpRequestMessage, HttpResponseMessage>? requestArm;
    private readonly CancellationTokenSource lifetime = new();
    private bool authenticated;
    private string? principal;
    private string? reviewSubject;
    private string[]? approvedGrants;
    private GraphObservation? observation;
    private bool disposed;
    private bool verified;
    private const string ApplicationReadScope = "Application.Read.All";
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
        if (options.Purpose is not ("pimPlan" or "pimPilot") || disposed || !authenticated || !Guid.TryParse(sessionId, out _) || sequence < 1)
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
                next = page.RootElement.TryGetProperty("@odata.nextLink", out var link) && link.ValueKind != JsonValueKind.Null ? link.GetString() : null;
            }
            return rows;
        }
        var metadata = Collection(RoleDefinitionsUri);
        var classifications = new Dictionary<Guid, bool>();
        foreach (var privileged in new[] { true, false })
        {
            foreach (var role in Collection("https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20" + (privileged ? "true" : "false")))
            {
                if (!Guid.TryParse(role.GetProperty("id").GetString(), out var id) || id == Guid.Empty ||
                    role.GetProperty("isPrivileged").ValueKind is not (JsonValueKind.True or JsonValueKind.False) ||
                    role.GetProperty("isPrivileged").GetBoolean() != privileged || !classifications.TryAdd(id, privileged))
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

    private static readonly Dictionary<string, string> PimReads = new(StringComparer.Ordinal)
    {
        [RoleDefinitionsUri] = "RoleManagement.Read.Directory",
        ["https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20true"] = "RoleManagement.Read.Directory",
        ["https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20false"] = "RoleManagement.Read.Directory",
        ["https://graph.microsoft.com/v1.0/policies/roleManagementPolicyAssignments?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$top=999"] = "RoleManagementPolicy.Read.Directory",
        ["https://graph.microsoft.com/v1.0/policies/roleManagementPolicies?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$expand=rules&$top=999"] = "RoleManagementPolicy.Read.Directory",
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
            if (options.Purpose is not ("pimPlan" or "pimPilot") || disposed || !authenticated || verificationReads != 1 || ++pimReads > 100)
                throw new GraphBoundaryException("PimReadBudgetOrSessionRejected");
            var recoveryRule = pilotWritesArmed && pilotRecoveryReads.Remove(uri);
            string? requiredScope;
            if (recoveryRule)
                requiredScope = "RoleManagementPolicy.ReadWrite.Directory";
            else if (!PimReads.TryGetValue(uri, out requiredScope) && !pimContinuations.Remove(uri, out requiredScope))
                throw new GraphBoundaryException("UnregisteredPimRead");
            var pilotEquivalent = options.Purpose == "pimPilot" ? requiredScope switch
            {
                "AuthenticationContext.Read.All" => "AuthenticationContext.ReadWrite.All",
                "RoleManagementPolicy.Read.Directory" => "RoleManagementPolicy.ReadWrite.Directory",
                _ => null
            } : null;
            if (!options.Scopes.Contains(requiredScope, StringComparer.OrdinalIgnoreCase) &&
                (pilotEquivalent is null || !options.Scopes.Contains(pilotEquivalent, StringComparer.OrdinalIgnoreCase)))
                throw new GraphBoundaryException("GraphDelegatedScopeMissing");
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            timeout.CancelAfter(TimeSpan.FromSeconds(30));
            var result = connectOrReadContext(false);
            var grants = Validate(result);
            using var request = new HttpRequestMessage(HttpMethod.Get, uri);
            request.Headers.CacheControl = new CacheControlHeaderValue { NoCache = true };
            pimReadsAttempted++;
            Progress("readStarted", grants);
            using var response = requestGraph(request);
            RequireReadSuccess(response);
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
            using var json = JsonDocument.Parse(bytes.ToArray());
            if (json.RootElement.ValueKind != JsonValueKind.Object)
                throw new GraphBoundaryException("InvalidPimResponse");
            if (recoveryRule)
            {
                if (!json.RootElement.TryGetProperty("id", out var ruleId) || ruleId.ValueKind != JsonValueKind.String ||
                    !uri.AsSpan(uri.LastIndexOf('/') + 1).SequenceEqual(ruleId.GetString().AsSpan()) ||
                    json.RootElement.TryGetProperty("@odata.nextLink", out _))
                    throw new GraphBoundaryException("InvalidPimResponse");
            }
            else if (!json.RootElement.TryGetProperty("value", out var values) || values.ValueKind != JsonValueKind.Array)
                throw new GraphBoundaryException("InvalidPimResponse");
            if (json.RootElement.TryGetProperty("@odata.nextLink", out var next) && next.ValueKind != JsonValueKind.Null)
            {
                var link = next.GetString() ?? throw new GraphBoundaryException("InvalidPimResponse");
                var current = new Uri(uri);
                if (link.Length > 8192 || !Uri.TryCreate(link, UriKind.Absolute, out var target) ||
                    target.Scheme != "https" || target.Host != "graph.microsoft.com" || target.Port != 443 ||
                    target.UserInfo.Length != 0 || target.Fragment.Length != 0 || target.AbsolutePath != current.AbsolutePath ||
                    link == uri || pimContinuations.ContainsKey(link) || !SameCollectionQuery(current, target))
                    throw new GraphBoundaryException("InvalidPimResponse");
                // Only the exact continuation returned by this protected response
                // may be used, for the same collection and permission.
                pimContinuations.Add(link, requiredScope);
            }
            Validate(connectOrReadContext(false));
            pimReadsCompleted++;
            Progress("readCompleted", grants);
            body = json.RootElement.GetRawText();
        });
        return body!;
    }

    private bool pilotWritesArmed;
    private readonly HashSet<string> pilotRecoveryReads = new(StringComparer.Ordinal);
    private readonly List<PimWriteObservation> pilotWriteEvidence = [];
    public string PilotWriteEvidenceJson() => JsonSerializer.Serialize(pilotWriteEvidence, Bootstrap.JsonOptions);
    public void SetPilotWritesArmed(bool armed)
    {
        if (options.Purpose != "pimPilot" || disposed) throw new GraphBoundaryException("InvalidPimSession");
        if (armed) pilotWriteEvidence.Clear();
        pilotRecoveryReads.Clear();
        pilotWritesArmed = armed;
    }

    // Only the pinned engine calls this, inside the worker's consumed approval.
    // Never retry a write: response loss leaves a durable uncertain intent.
    public string RequestPimJson(string method, string uri, string? body)
    {
        if (method == "GET" && string.IsNullOrEmpty(body)) return ReadPimJson(uri);
        if (options.Purpose != "pimPilot" || !pilotWritesArmed || disposed || !authenticated || body is null || body.Length > 262144)
            throw new GraphBoundaryException("InvalidPimSession");
        var context = method == "PATCH" && System.Text.RegularExpressions.Regex.IsMatch(uri,
            @"\Ahttps://graph\.microsoft\.com/v1\.0/identity/conditionalAccess/authenticationContextClassReferences/c(?:[1-9]|1[0-9]|2[0-5])\z");
        var ca = (method == "POST" && uri == "https://graph.microsoft.com/beta/identity/conditionalAccess/policies") ||
            (method == "PATCH" && System.Text.RegularExpressions.Regex.IsMatch(uri,
            @"\Ahttps://graph\.microsoft\.com/beta/identity/conditionalAccess/policies/[a-fA-F0-9-]{36}\z"));
        var role = method == "PATCH" && System.Text.RegularExpressions.Regex.IsMatch(uri,
            @"\Ahttps://graph\.microsoft\.com/v1\.0/policies/roleManagementPolicies/[a-zA-Z0-9_-]{1,256}/rules/(?:AuthenticationContext_EndUser_Assignment|Enablement_EndUser_Assignment)\z");
        if (!context && !ca && !role) throw new GraphBoundaryException("UnregisteredPimWrite");
        pilotRecoveryReads.Clear();
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
        timeout.CancelAfter(TimeSpan.FromSeconds(30));
        GraphContext result;
        try {
            result = connectOrReadContext(false);
            Validate(result);
        } catch { Dispose(); throw; }
        using var request = new HttpRequestMessage(new HttpMethod(method), uri);
        request.Content = new StringContent(body, Encoding.UTF8, "application/json");
        var index = pilotWriteEvidence.Count;
        pilotWriteEvidence.Add(new(method, uri, "verificationRequired"));
        void Outcome(string value) => pilotWriteEvidence[index] = new(method, uri, value);
        GraphBoundaryException RejectWrite()
        {
            Outcome("rejected");
            // The pinned engine rereads both rules before compensating. Permit
            // one read of each rule from the same policy after a definite rejection.
            if (role && uri.EndsWith("/AuthenticationContext_EndUser_Assignment", StringComparison.Ordinal))
            {
                pilotRecoveryReads.Add(uri);
                pilotRecoveryReads.Add(uri[..(uri.LastIndexOf('/') + 1)] + "Enablement_EndUser_Assignment");
            }
            return new GraphBoundaryException("PimWriteRejected");
        }
        HttpResponseMessage response;
        try { response = requestGraph(request); }
        catch (Exception error) when (error.GetBaseException() is GraphBoundaryException { Code: "PimWriteRejected" })
        {
            throw RejectWrite();
        }
        catch { Outcome("uncertain"); Dispose(); throw new GraphBoundaryException("PimWriteUncertain"); }
        using (response) {
            // A definite rejection permits the engine's legacy-MFA compensation.
            if (!response.IsSuccessStatusCode) {
                if ((int)response.StatusCode >= 500 || (int)response.StatusCode is >= 300 and < 400 || (int)response.StatusCode == 408) {
                    Outcome("uncertain"); Dispose(); throw new GraphBoundaryException("PimWriteUncertain");
                }
                throw RejectWrite();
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
                Validate(connectOrReadContext(false));
                Outcome("confirmed");
                return bytes.Length == 0 ? "null" : Encoding.UTF8.GetString(bytes);
            } catch { Outcome("uncertain"); Dispose(); throw new GraphBoundaryException("PimWriteUncertain"); }
        }
    }

    internal OwnedGraphSession(SessionOptions options, Func<bool, GraphContext> connectOrReadContext,
        Func<HttpRequestMessage, HttpResponseMessage> requestGraph,
        Func<string, string>? readArmSubject = null, Func<string, HttpRequestMessage, HttpResponseMessage>? requestArm = null)
    {
        this.options = options;
        this.connectOrReadContext = connectOrReadContext;
        this.requestGraph = requestGraph;
        this.readArmSubject = readArmSubject;
        this.requestArm = requestArm;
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
            options.Scopes.Any(s => s is not ("AuthenticationContext.Read.All" or "Policy.Read.All" or "RoleManagement.Read.Directory" or "RoleManagementPolicy.Read.Directory"))))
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

    private string[] Validate(GraphContext result)
    {
        if (disposed || !string.Equals(result.ClientId, options.ClientId, StringComparison.OrdinalIgnoreCase) ||
            !string.Equals(result.Account, options.Account, StringComparison.OrdinalIgnoreCase) ||
            !string.Equals(result.TenantId, options.TenantId, StringComparison.OrdinalIgnoreCase) ||
            result.AuthType != "Delegated" || result.ContextScope != "Process" || result.Environment != "Global" ||
            string.IsNullOrWhiteSpace(result.Principal))
            throw new GraphBoundaryException("GraphIdentityMismatch");
        var grants = result.Scopes.Select(scope => scope.StartsWith(options.Resource + "/", StringComparison.OrdinalIgnoreCase)
            ? scope[(options.Resource.Length + 1)..] : scope).Distinct(StringComparer.OrdinalIgnoreCase).Order(StringComparer.OrdinalIgnoreCase).ToArray();
        if (grants.Any(scope => scope.Contains('/') || scope.Contains(':')) || options.Scopes.Any(scope => !grants.Contains(scope, StringComparer.OrdinalIgnoreCase)))
            throw new GraphBoundaryException("GraphDelegatedScopeMissing");
        if (principal is not null && (principal != IdentityKey(result) || approvedGrants is null || !approvedGrants.SequenceEqual(grants, StringComparer.OrdinalIgnoreCase)))
            throw new GraphBoundaryException("GraphIdentityOrGrantsChanged");
        return grants;
    }

    private static string IdentityKey(GraphContext result) => result.Principal + "|" + (result.Subject ?? "");

    private void Guard(Action operation)
    {
        try { operation(); }
        catch { Dispose(); throw; }
    }

    public void Authenticate() => Guard(() =>
    {
        if (disposed || authenticated) throw new InvalidOperationException("One explicit authentication per owned session.");
        var result = connectOrReadContext(true);
        approvedGrants = Validate(result);
        authenticated = true;
        principal = IdentityKey(result);
        observation = Observe(approvedGrants);
    });

    // The protected /me response supplies the tenant-local subject for the ARM join.
    private string ReadReviewSubject(HttpResponseMessage response, GraphContext result)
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
        if (id == Guid.Empty || result.Subject is not null &&
            (!Guid.TryParseExact(result.Subject, "D", out var local) || local != id))
            throw new GraphBoundaryException("GraphIdentityMismatch");
        return FingerprintSubject(id);
    }

    private string FingerprintSubject(Guid id)
    {
        var input = $"azd-gui:typed-review:arm-user:v1\0{Guid.Parse(options.TenantId):D}\0{id:D}";
        return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(input))).ToLowerInvariant();
    }

    public void Probe() => Guard(() =>
    {
        if (disposed || !authenticated) throw new InvalidOperationException("No owned authenticated credential.");
        if (options.Purpose is ("pimPlan" or "pimPilot") && verificationReads != 0) throw new GraphBoundaryException("PimVerificationBudgetExceeded");
        // The Microsoft Graph PowerShell worker owns the connection and refresh.
        // Check that context before sending through the bounded HTTP client.
        var result = connectOrReadContext(false);
        var grants = Validate(result);
        using var request = new HttpRequestMessage(HttpMethod.Get, options.ProbeUri);
        request.Headers.CacheControl = new CacheControlHeaderValue { NoCache = true };
        verificationReads++;
        Progress("verificationStarted", grants);
        using var response = requestGraph(request);
        RequireReadSuccess(response);
        if (options.SavedReview)
        {
            var subject = ReadReviewSubject(response, result);
            if (reviewSubject is not null && reviewSubject != subject)
                throw new GraphBoundaryException("GraphIdentityMismatch");
            reviewSubject = subject;
        }
        Validate(connectOrReadContext(false));
        Progress("verificationCompleted", grants);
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
            Validate(connectOrReadContext(false));
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            timeout.CancelAfter(TimeSpan.FromSeconds(10));
            using var request = new HttpRequestMessage(HttpMethod.Get,
                $"https://graph.microsoft.com/v1.0/applications/{id:D}?$select=id,appId,signInAudience,identifierUris,api");
            request.Headers.CacheControl = new CacheControlHeaderValue { NoCache = true };
            using var response = requestGraph(request);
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
            Validate(connectOrReadContext(false));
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
        lifetime.Cancel(); lifetime.Dispose();
        authenticated = false; principal = null; approvedGrants = null; // Retain only whitelist identity/counter evidence for the terminal receipt.
        pimContinuations.Clear();
        // The owning process exits next, disposing its solely in-memory SDK cache.
    }
}
