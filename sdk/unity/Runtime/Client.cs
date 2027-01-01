using System;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using Newtonsoft.Json.Linq;

namespace Keldryon
{
    public sealed class RpcException : Exception
    {
        public int Status { get; }
        public string Code => Message;
        internal RpcException(int status, string code) : base(code) => Status = status;
    }

    public sealed partial class PublicClient
    {
        private readonly Rpc rpc;
        public PublicClient(int port) => rpc = new Rpc(port, null);
    }

    public sealed partial class PlayerClient
    {
        private readonly Rpc rpc;
        public PlayerClient(int port, string token) : this(port, token, null) { }

        internal PlayerClient(int port, string token, HttpClient http)
        {
            if (token == null || !Regex.IsMatch(token, @"\A[a-f0-9]{64}\z"))
                throw new RpcException(0, "invalid_credentials");
            rpc = new Rpc(port, token, http);
        }
    }

    internal sealed class Rpc
    {
        private static readonly HttpClient Shared = new HttpClient(new HttpClientHandler
        {
            UseCookies = false,
            AllowAutoRedirect = false,
            UseProxy = false
        })
        {
            Timeout = TimeSpan.FromSeconds(6),
            MaxResponseContentBufferSize = 4 * 1024 * 1024
        };

        private readonly HttpClient http;
        private readonly string endpoint;
        private readonly string credential;

        internal Rpc(int port, string token, HttpClient client = null)
        {
            if (port < 1 || port > 65535) throw new RpcException(0, "invalid_port");
            endpoint = $"http://127.0.0.1:{port}/v1/rpc/";
            credential = token;
            http = client ?? Shared;
        }

        internal async Task<T> Post<T>(string op, JObject input, Func<JToken, T> read,
            CancellationToken cancellation)
        {
            cancellation.ThrowIfCancellationRequested();
            using var request = new HttpRequestMessage(HttpMethod.Post, endpoint + op);
            request.Content = new ByteArrayContent(Wire.Encode(input));
            request.Content.Headers.ContentType = new MediaTypeHeaderValue("application/json");
            if (credential != null)
                request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", credential);
            try
            {
                // One attempt only. A lost response may follow a committed move.
                using var response = await http.SendAsync(request, cancellation);
                var bytes = await response.Content.ReadAsByteArrayAsync();
                cancellation.ThrowIfCancellationRequested();
                return Wire.Decode((int)response.StatusCode, bytes, read);
            }
            catch (OperationCanceledException) when (!cancellation.IsCancellationRequested)
            {
                throw new RpcException(0, "timeout");
            }
            catch (HttpRequestException)
            {
                cancellation.ThrowIfCancellationRequested();
                throw new RpcException(0, "transport");
            }
        }
    }
}
