using System;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Keldryon;
using Keldryon.Samples;
using Newtonsoft.Json.Linq;

internal static class Checks
{
    private const string Snapshot = @"{""match_id"":17,""state"":""playing"",""first_id"":42,
        ""second_id"":11,""first_ready"":true,""second_ready"":true,""turn_seconds"":60,
        ""expires_at"":1800000000000,""turn_id"":11,""version"":1,""remaining"":9,
        ""last_take"":3,""winner_id"":null}";

    private static void Check(bool value)
    {
        if (!value) throw new InvalidOperationException("C# contract check failed");
    }

    private static void Reject(Action action, string expected)
    {
        try { action(); }
        catch (RpcException e) when (e.Code == expected) { return; }
        throw new InvalidOperationException("Missing rejection: " + expected);
    }

    private static MatchMoveOutput Read(string json)
        => Wire.Decode(200, Encoding.UTF8.GetBytes(json), t => new MatchMoveOutput(t));

    private static void Contract()
    {
        var live = Read(Snapshot);
        Check(live.WinnerId == null && live.MatchId == 17 && live.ExpiresAt == 1800000000000);
        foreach (string invalid in new[]
        {
            Snapshot.Replace(",\"winner_id\":null", ""),
            Snapshot.Replace("\"winner_id\":null", "\"extra\":null"),
            Snapshot.Replace("\"winner_id\":null", "\"winner_id\":\"1\""),
            Snapshot.Replace("\"winner_id\":null", "\"winner_id\":9007199254740992"),
            Snapshot.Replace("\"turn_id\":11", "\"turn_id\":11,\"turn_id\":12"),
            Snapshot.Replace("\"first_ready\":true", "\"first_ready\":1"),
            Snapshot + "{}"
        }) Reject(() => Read(invalid), "invalid_response");

        var queue = new QueueJoinInput("local", 60, maxWinGap: 0);
        Check(JToken.DeepEquals(queue.Write(),
            JObject.Parse(@"{""region"":""local"",""turn_seconds"":60,""max_win_gap"":0}")));
        var data = new JArray(0.25, false, -9007199254740991L, JValue.CreateNull());
        var put = new ObjectBatchInputPutsItem(9007199254740991L, "save", 0, data, false);
        var batch = new ObjectBatchInput("abc", new[] { put });
        var actual = JObject.Parse(Encoding.UTF8.GetString(Wire.Encode(batch.Write())));
        Check(JToken.DeepEquals(actual, JObject.Parse(@"{
            ""request_id"":""abc"",""puts"":[{""owner_id"":9007199254740991,
            ""name"":""save"",""version"":0,""data"":[0.25,false,-9007199254740991,null],
            ""public_read"":false}]}")));
        Reject(() => Wire.Encode(new ProfilePutInput(1, 0, new JValue(double.NaN)).Write()), "invalid_input");
        Reject(() => Wire.Encode(new MatchGetInput(9007199254740992L).Write()), "invalid_input");
        Reject(() => Wire.Decode(409, Encoding.UTF8.GetBytes("{\"error\":\"conflict\"}"),
            t => new MatchMoveOutput(t)), "conflict");
        Reject(() => new PlayerClient(1, "bad"), "invalid_credentials");
        Check(typeof(PublicClient).GetMethod("MatchMoveAsync") == null &&
              typeof(PlayerClient).GetMethod("AuthRegisterAsync") == null &&
              typeof(PlayerClient).GetMethod("AdminAllocateAsync") == null);
    }

    // Complete the operation even after cancellation, like a delayed response after commit.
    private sealed class Delayed : HttpMessageHandler
    {
        internal int Sent;
        internal readonly TaskCompletionSource<bool> Release = new TaskCompletionSource<bool>();
        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request,
            CancellationToken cancellation)
        {
            Sent++;
            Check(request.RequestUri.AbsolutePath == "/v1/rpc/match.move");
            Check(request.Headers.Authorization.Scheme == "Bearer");
            Check(JToken.DeepEquals(JObject.Parse(await request.Content.ReadAsStringAsync()),
                JObject.Parse(@"{""match_id"":17,""version"":0,""take"":3}")));
            await Release.Task;
            return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(Snapshot) };
        }
    }

    private static async Task Cancellation(bool close)
    {
        using var scene = new CancellationTokenSource();
        using var handler = new Delayed();
        using var client = new HttpClient(handler);
        var player = new PlayerClient(1, new string('a', 64), client);
        var input = new MatchMoveInput(17, 0, 3);
        var task = player.MatchMoveAsync(input, scene.Token);
        Check(handler.Sent == 1 && !task.IsCompleted);
        if (close) scene.Cancel();
        handler.Release.SetResult(true);
        int updates = 0;
        try
        {
            var move = await task;
            Check(move.Version == 1);
            updates++;
        }
        catch (OperationCanceledException) when (close) { }
        Check(updates == (close ? 0 : 1) && handler.Sent == 1);
        if (close)
        {
            try { await player.MatchMoveAsync(input, scene.Token); }
            catch (OperationCanceledException) { Check(handler.Sent == 1); return; }
            throw new InvalidOperationException("Call after cancellation");
        }
    }

    // The server has already replied. Deliver cancellation before the SDK sees the body.
    private sealed class AfterCommit : DelegatingHandler
    {
        internal readonly CancellationTokenSource Scene = new CancellationTokenSource();

        internal AfterCommit() : base(new HttpClientHandler
        {
            AllowAutoRedirect = false, UseProxy = false, UseCookies = false
        }) { }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request,
            CancellationToken cancellation)
        {
            var reply = await base.SendAsync(request, cancellation);
            Check(reply.StatusCode == HttpStatusCode.OK);
            await reply.Content.LoadIntoBufferAsync();
            Scene.Cancel();
            return reply;
        }
    }

    private static async Task CancelCommittedMove(int port)
    {
        long id = long.Parse(Console.ReadLine());
        using var handler = new AfterCommit();
        using var scene = handler.Scene;
        using var client = new HttpClient(handler) { Timeout = TimeSpan.FromSeconds(6) };
        var player = new PlayerClient(port, Console.ReadLine(), client);
        try
        {
            await player.MatchMoveAsync(new MatchMoveInput(id, 0, 3), scene.Token);
            throw new InvalidOperationException("Late result after cancellation");
        }
        catch (OperationCanceledException) when (scene.IsCancellationRequested)
        {
            Console.WriteLine("cancelled");
        }
    }

    public static async Task Main(string[] args)
    {
        if (args.Length == 0)
        {
            Contract();
            await Cancellation(false);
            await Cancellation(true);
            Console.WriteLine("C# fixtures and delayed response OK");
            return;
        }
        if (args.Length == 2 && args[1] == "cancel")
        {
            await CancelCommittedMove(int.Parse(args[0]));
            return;
        }
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(35));
        var game = await Sparks.PlayAsync(int.Parse(args[0]), timeout.Token);
        Check(game.Version == 6 && game.WinnerId == game.SecondId);
        Console.WriteLine("finished v6 second");
    }
}
