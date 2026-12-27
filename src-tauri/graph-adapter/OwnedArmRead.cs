using System.Text.Json;
using System.Text.RegularExpressions;

namespace AzdGui.GraphAdapter;

public sealed partial class OwnedGraphSession
{
    private static readonly Regex ArmGroup = new(@"\A[a-zA-Z0-9_().-]{1,90}\z");
    private static readonly Regex ArmDeployment = new(@"\A[a-zA-Z0-9_.()-]{1,64}\z");
    private static readonly Regex ArmWorkflow = new(@"\A[a-zA-Z0-9][a-zA-Z0-9_-]{0,79}\z");

    // Azure CLI authorizes the fixed ARM requests for the verified account.
    public string ReadPriorArmJson(string subscription, string group, string deployment, string workflow, string operation)
    {
        string? projected = null;
        Guard(() =>
        {
            if (!options.SavedReview || !verified || !authenticated || requestArm is null || readArmSubject is null || reviewSubject is null ||
                !Guid.TryParseExact(subscription, "D", out var sub) ||
                sub == Guid.Empty || !ArmGroup.IsMatch(group) || group.EndsWith('.') ||
                !ArmDeployment.IsMatch(deployment) || deployment is "." or ".." ||
                (workflow.Length != 0 ? !ArmWorkflow.IsMatch(workflow) : operation is "workflow" or "callback"))
                throw new GraphBoundaryException("ArmReviewUnavailable");
            Validate(connectOrReadContext(false));

            var prefix = $"/subscriptions/{sub:D}";
            var resources = $"{prefix}/resourceGroups/{group}/providers";
            var workflowId = $"{resources}/Microsoft.Logic/workflows/{workflow}";
            var (method, path) = operation switch
            {
                "subscription" => (HttpMethod.Get, $"{prefix}?api-version=2022-12-01"),
                "deployment" => (HttpMethod.Get, $"{resources}/Microsoft.Resources/deployments/{deployment}?api-version=2025-04-01"),
                "workflow" => (HttpMethod.Get, $"{workflowId}?api-version=2019-05-01"),
                "callback" => (HttpMethod.Post, $"{workflowId}/triggers/manual/listCallbackUrl?api-version=2019-05-01"),
                _ => throw new GraphBoundaryException("ArmReviewUnavailable")
            };

            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            timeout.CancelAfter(TimeSpan.FromSeconds(12));
            using var request = new HttpRequestMessage(method, "https://management.azure.com" + path);
            var subscriptionId = sub.ToString("D");
            if (!Guid.TryParseExact(readArmSubject(subscriptionId), "D", out var subject) || subject == Guid.Empty ||
                !string.Equals(FingerprintSubject(subject), reviewSubject, StringComparison.Ordinal))
                throw new GraphBoundaryException("ArmReviewUnavailable");
            using var response = requestArm(subscriptionId, request);
            const int limit = 1024 * 1024;
            if ((int)response.StatusCode != 200 || response.Content.Headers.ContentLength > limit)
                throw new GraphBoundaryException("ArmReviewUnavailable");
            using var stream = response.Content.ReadAsStreamAsync(timeout.Token).GetAwaiter().GetResult();
            var buffer = new byte[limit + 1];
            int count = stream.ReadAtLeastAsync(buffer, buffer.Length, false, timeout.Token).AsTask().GetAwaiter().GetResult();
            if (count > limit) throw new GraphBoundaryException("ArmReviewUnavailable");
            using var body = JsonDocument.Parse(buffer.AsMemory(0, count), new JsonDocumentOptions { MaxDepth = 32 });
            projected = ProjectArm(operation, body.RootElement);
            Validate(connectOrReadContext(false));
        });
        return projected!;
    }

    private static JsonElement ArmProperty(JsonElement element, string name)
    {
        JsonElement value = default;
        foreach (var property in element.EnumerateObject())
        {
            if (!property.NameEquals(name)) continue;
            if (value.ValueKind != JsonValueKind.Undefined) throw new GraphBoundaryException("ArmReviewUnavailable");
            value = property.Value;
        }
        if (value.ValueKind == JsonValueKind.Undefined) throw new GraphBoundaryException("ArmReviewUnavailable");
        return value;
    }

    private static string ArmString(JsonElement element, string name)
    {
        var value = ArmProperty(element, name).GetString();
        return value is { Length: > 0 and <= 1024 } && !value.Any(char.IsControl)
            ? value : throw new GraphBoundaryException("ArmReviewUnavailable");
    }

    private static string ProjectArm(string operation, JsonElement root)
    {
        object value;
        switch (operation)
        {
            case "subscription":
                value = new { subscriptionId = ArmString(root, "subscriptionId"), tenantId = ArmString(root, "tenantId"), state = ArmString(root, "state") };
                break;
            case "deployment":
                var properties = ArmProperty(root, "properties");
                var outputs = ArmProperty(properties, "outputs");
                var workflowOutputs = new Dictionary<string, object>();
                foreach (var name in new[] { "AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID", "AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID" })
                {
                    var output = ArmProperty(outputs, name);
                    workflowOutputs.Add(name, new { type = ArmString(output, "type"), value = ArmString(output, "value") });
                }
                value = new { id = ArmString(root, "id"), properties = new {
                    provisioningState = ArmString(properties, "provisioningState"),
                    outputs = workflowOutputs
                } };
                break;
            case "workflow":
                value = new { id = ArmString(root, "id"), principalId = ArmString(ArmProperty(root, "identity"), "principalId") };
                break;
            case "callback":
                var basePath = ArmString(root, "basePath");
                if (!Uri.TryCreate(basePath, UriKind.Absolute, out var endpoint) || endpoint.Scheme != "https" ||
                    !endpoint.IsDefaultPort || endpoint.UserInfo.Length != 0 || endpoint.Query.Length != 0 ||
                    endpoint.Fragment.Length != 0 || endpoint.HostNameType != UriHostNameType.Dns ||
                    basePath.Any(c => char.IsWhiteSpace(c) || c == '\\'))
                    throw new GraphBoundaryException("ArmReviewUnavailable");
                value = new { basePath };
                break;
            default:
                throw new GraphBoundaryException("ArmReviewUnavailable");
        }
        return JsonSerializer.Serialize(value, Bootstrap.JsonOptions);
    }
}
