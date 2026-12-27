using System.Net;
using System.Text.Json;
using System.Text.Json.Nodes;
using AzdGui.GraphAdapter;

namespace AzdGui.GraphAdapter.Tests;

// Public only in this test assembly. Production publishes no test factory.
public static class TestFactory
{
    public static OwnedGraphSession Create(string bindingJson, string controlFile)
    {
        var options = JsonSerializer.Deserialize<SessionOptions>(bindingJson, Bootstrap.JsonOptions)!;
        var backend = new FakeGraphCredential(options, controlFile);
        return new OwnedGraphSession(options, backend.ReadContext, backend.Send, backend.GetArmSubject, (_, request) => backend.Send(request));
    }
}

internal sealed record Control(string Account, string Mode, int DelayMs, int AuthDelayMs = 0, bool ExtraGrants = false, int ResponseStatus = 200, bool SpoofPimProgress = false,
    string? FailWriteSuffix = null, int FailWriteStatus = 400, bool LosePostResponse = false, int WriteDelayMs = 0);
internal sealed record Account(string Username, string Identifier, string Environment = "login.microsoftonline.com");

internal sealed class FakeGraphCredential(SessionOptions options, string controlFile)
{
    private readonly string owner = Guid.NewGuid().ToString();
    private Account? selected;
    private string ReviewId => Control.Mode == "otherReviewUser"
        ? "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb" : "abababab-abab-4bab-8bab-abababababab";
    internal Control Control => JsonSerializer.Deserialize<Control>(File.ReadAllText(controlFile), Bootstrap.JsonOptions)!;
    public string ClientId => Control.Mode == "client" ? "44444444-4444-4444-8444-444444444444" : options.ClientId;
    internal void Log(object value) => File.AppendAllText(Path.Combine(Path.GetDirectoryName(controlFile)!, "calls.jsonl"), JsonSerializer.Serialize(value) + "\n");

    public GraphContext ReadContext(bool interactive)
    {
        var control = Control;
        if (interactive)
        {
            if (control.AuthDelayMs > 0)
            {
                Log(new { kind = "authenticate-start", pid = Environment.ProcessId });
                Task.Delay(control.AuthDelayMs).GetAwaiter().GetResult();
            }
            selected = new Account(control.Account, "operator-home-account.11111111-1111-4111-8111-111111111111");
            Log(new { kind = "connect", pid = Environment.ProcessId, scopes = options.Scopes,
                requestedScopes = options.Scopes.Select(scope => options.Resource + "/" + scope), owner });
        }
        else if (control.Mode is "silentRequired" or "missing" or "cached" or "applicationExpired")
            throw new GraphBoundaryException("GraphInteractionRequired");
        return Result();
    }

    public string GetArmSubject(string subscription)
    {
        if (!Guid.TryParseExact(subscription, "D", out _)) throw new InvalidOperationException("Missing subscription.");
        var mode = Control.Mode;
        if (mode is "armConsentRequired" or "armForeignScope") throw new GraphBoundaryException("ArmReviewUnavailable");
        return mode == "armForeignSubject" ? "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb" : ReviewId;
    }

    public HttpResponseMessage Send(HttpRequestMessage request) =>
        SendAsync(request, CancellationToken.None).GetAwaiter().GetResult();

    private GraphContext Result()
    {
        var control = Control;
        var actual = control.Mode == "account" ? new Account("other@example.test", selected!.Identifier)
            : control.Mode == "authority" ? new Account(options.Account, selected!.Identifier, "login.microsoftonline.us")
            : control.Mode == "principal" ? new Account(options.Account, "different-home-account.11111111-1111-4111-8111-111111111111") : selected!;
        var grants = options.Scopes.ToList();
        if (control.ExtraGrants) grants.Add("User.Read");
        if (control.Mode is "extraScopes" or "initialExtra") grants.Add(options.Scopes.Contains("Policy.Read.All") ? "User.Read" : "Policy.Read.All");
        if (control.Mode == "scopes") grants.Clear();
        if (control.Mode == "unrequestedApplicationGrant") grants.Add("Application.Read.All");
        if (control.Mode == "resource") grants = ["https://graph.microsoft.us/Directory.Read.All"];
        var unique = options.ProbeUri == "https://graph.microsoft.com/v1.0/me?$select=id"
            ? ReviewId : "synthetic-user";
        return new GraphContext(ClientId, control.Mode == "tenant" ? "33333333-3333-4333-8333-333333333333" : options.TenantId,
            actual!.Username, actual.Identifier, control.Mode == "object" ? "different-user-object" : unique,
            grants.ToArray(), control.Mode == "appOnly" ? "AppOnly" : "Delegated", "Process",
            actual.Environment == "login.microsoftonline.com" ? "Global" : "USGov");

    }

    internal async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellation)
    {
        var control = Control;
        if (request.RequestUri?.Host == "management.azure.com")
        {
            var uri = request.RequestUri;
            Log(new { kind = "arm-read", method = request.Method.Method, path = uri.AbsolutePath, query = uri.Query });
            return new HttpResponseMessage(HttpStatusCode.OK) {
                Content = new StringContent(File.ReadAllText(Path.Combine(Path.GetDirectoryName(controlFile)!, "arm.json")))
            };
        }
        if (request.RequestUri?.AbsolutePath.StartsWith("/v1.0/applications/", StringComparison.Ordinal) == true)
        {
            if (request.Method != HttpMethod.Get || request.Content is not null)
                throw new InvalidOperationException("Expected the already verified credential and one bodyless GET.");
            Log(new { kind = "application-read", pid = Environment.ProcessId, uri = request.RequestUri.AbsoluteUri, method = request.Method.Method });
            var responseBody = Path.Combine(Path.GetDirectoryName(controlFile)!, "application.json");
            return new HttpResponseMessage((HttpStatusCode)control.ResponseStatus) {
                Content = control.Mode == "applicationOversizedStream"
                    ? new StreamContent(new NonSeekableBody(new byte[8193]))
                    : new StringContent(File.ReadAllText(responseBody))
            };
        }
        if (request.RequestUri is null || (Control.Mode != "pilot" && request.Method != HttpMethod.Get) || (Control.Mode is not ("pim" or "pilot") && request.RequestUri.AbsoluteUri != options.ProbeUri))
            throw new InvalidOperationException("Protected HTTP request used another credential or resource.");
        if (control.Mode == "pilot" && request.Method != HttpMethod.Get) return await SendPilotWriteAsync(request, control, cancellation);
        Log(new { kind = "protected-read-start", pid = Environment.ProcessId, uri = request.RequestUri.AbsoluteUri, owner });
        if (control.DelayMs > 0) await Task.Delay(control.DelayMs, cancellation);
        if (control.Mode == "changeDuringRead")
            File.WriteAllText(controlFile, JsonSerializer.Serialize(control with { Mode = "client" }, Bootstrap.JsonOptions));
        if (control.Mode == "spoof") Console.WriteLine("AZD_GRAPH_RPC:{\"sequence\":1,\"sessionId\":\"foreign\",\"requirementsDigest\":\"foreign\",\"processId\":1,\"action\":\"probe\",\"ok\":true,\"evidence\":null}");
        if (control.Mode == "oversized") Console.WriteLine(new string('X', 70000));
        if (control.Mode == "malformed") Console.WriteLine("AZD_GRAPH_RPC:{");
        Log(new { kind = "protected-read-end", pid = Environment.ProcessId, owner });
        if (control.SpoofPimProgress && request.RequestUri.AbsoluteUri != options.ProbeUri) Console.WriteLine("AZD_GRAPH_PROGRESS:" + JsonSerializer.Serialize(new {
            sequence = 4, sessionId = "foreign", requirementsDigest = "foreign", processId = 1, kind = "readCompleted",
            evidence = new GraphObservation(options.Account, options.TenantId, options.ClientId, options.Resource, options.Scopes,
                PrincipalFingerprint: new string('a', 64), VerificationReads: 1, PimReadsAttempted: 1, PimReadsCompleted: 1)
        }, Bootstrap.JsonOptions));
        var response = new HttpResponseMessage(control.ResponseStatus != 200 ? (HttpStatusCode)control.ResponseStatus : control.Mode == "denied" ? HttpStatusCode.Forbidden : control.Mode == "redirect" ? HttpStatusCode.Found : HttpStatusCode.OK);
        if (options.ProbeUri == "https://graph.microsoft.com/v1.0/me?$select=id")
        {
            var path = Path.Combine(Path.GetDirectoryName(controlFile)!, "me.json");
            var bytes = File.Exists(path) ? File.ReadAllBytes(path) :
                JsonSerializer.SerializeToUtf8Bytes(new Dictionary<string, string> {
                    ["@odata.context"] = "https://graph.microsoft.com/v1.0/$metadata#users(id)/$entity", ["id"] = ReviewId
                });
            response.Content = new StreamContent(new NonSeekableBody(bytes));
        }
        if (control.Mode is "pim" or "pilot")
        {
            var fixtures = JsonSerializer.Deserialize<Dictionary<string, JsonElement>>(File.ReadAllText(Path.Combine(Path.GetDirectoryName(controlFile)!, "responses.json")))!;
            var uri = request.RequestUri!.OriginalString;
            if (request.RequestUri.AbsoluteUri == options.ProbeUri)
                response.Content = new StringContent("{\"value\":[]}");
            else if (control.Mode == "pilot" && uri.Contains("/roleManagementPolicies/", StringComparison.Ordinal))
            {
                // The recovery read reflects writes made to the synthetic tenant.
                var segments = uri.Split('/');
                var policy = fixtures[RolePolicies].GetProperty("value").EnumerateArray()
                    .Single(candidate => candidate.GetProperty("id").GetString() == segments[^3]);
                var rule = policy.GetProperty("rules").EnumerateArray()
                    .Single(candidate => candidate.GetProperty("id").GetString() == segments[^1]);
                response.Content = new StringContent(rule.GetRawText());
            }
            else
                response.Content = new StringContent(fixtures[uri].GetRawText());
        }
        return response;
    }

    private const string RolePolicies = "https://graph.microsoft.com/v1.0/policies/roleManagementPolicies?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$expand=rules&$top=999";

    private sealed class NonSeekableBody(byte[] bytes) : MemoryStream(bytes)
    {
        public override bool CanSeek => false;
    }

    // Mutable synthetic tenant, persisted independently of worker lifetime. The
    // production credential/endpoint/body validation still executes before this
    // handler sees a request. No network request is dispatched by this backend.
    private async Task<HttpResponseMessage> SendPilotWriteAsync(HttpRequestMessage request, Control control, CancellationToken cancellation)
    {
        var uri = request.RequestUri!.OriginalString;
        var method = request.Method.Method;
        var body = JsonNode.Parse(await request.Content!.ReadAsStringAsync(cancellation))!.AsObject();
        Log(new { kind = "protected-write-start", pid = Environment.ProcessId, uri, method, body, owner });
        if (control.FailWriteSuffix is not null && uri.EndsWith(control.FailWriteSuffix, StringComparison.Ordinal))
        {
            Log(new { kind = "protected-write-rejected", pid = Environment.ProcessId, uri, status = control.FailWriteStatus, owner });
            return new HttpResponseMessage((HttpStatusCode)control.FailWriteStatus) { Content = new StringContent("{}") };
        }
        var path = Path.Combine(Path.GetDirectoryName(controlFile)!, "responses.json");
        var responses = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        JsonObject? created = null;
        if (uri.Contains("/authenticationContextClassReferences/", StringComparison.Ordinal))
        {
            var values = responses["https://graph.microsoft.com/v1.0/identity/conditionalAccess/authenticationContextClassReferences"]!["value"]!.AsArray();
            var id = uri.Split('/')[^1];
            var found = values.OfType<JsonObject>().SingleOrDefault(value => value["id"]!.GetValue<string>() == id);
            if (found is null) { found = new JsonObject { ["id"] = id }; values.Add(found); }
            foreach (var property in body) found[property.Key] = property.Value?.DeepClone();
        }
        else if (uri.Contains("/conditionalAccess/policies", StringComparison.Ordinal))
        {
            var values = responses["https://graph.microsoft.com/beta/identity/conditionalAccess/policies?$top=999"]!["value"]!.AsArray();
            if (method == "POST")
            {
                created = body.DeepClone().AsObject();
                created["id"] = Guid.NewGuid().ToString();
                values.Add(created);
            }
            else
            {
                var id = uri.Split('/')[^1];
                var found = values.OfType<JsonObject>().Single(value => value["id"]!.GetValue<string>() == id);
                foreach (var property in body) found[property.Key] = property.Value?.DeepClone();
            }
        }
        else if (uri.Contains("/roleManagementPolicies/", StringComparison.Ordinal))
        {
            var policies = responses[RolePolicies]!["value"]!.AsArray();
            var segments = uri.Split('/');
            var policy = policies.OfType<JsonObject>().Single(value => value["id"]!.GetValue<string>() == segments[^3]);
            var rule = policy["rules"]!.AsArray().OfType<JsonObject>().Single(value => value["id"]!.GetValue<string>() == segments[^1]);
            foreach (var property in body) rule[property.Key] = property.Value?.DeepClone();
        }
        else throw new InvalidOperationException("Unexpected synthetic pilot write.");
        var temporary = path + ".tmp";
        File.WriteAllText(temporary, responses.ToJsonString());
        File.Move(temporary, path, true);
        Log(new { kind = "protected-write-committed", pid = Environment.ProcessId, uri, method, owner });
        // Commit first, then withhold the reply. Cancellation/restart tests use
        // the committed marker to kill the actual worker while its write waits.
        if (control.WriteDelayMs > 0) await Task.Delay(control.WriteDelayMs, cancellation);
        if (control.LosePostResponse && method == "POST") throw new IOException("Synthetic response lost after committed POST.");
        return new HttpResponseMessage(method == "POST" ? HttpStatusCode.Created : HttpStatusCode.NoContent) {
            Content = new StringContent(created?.ToJsonString() ?? "")
        };
    }
}
