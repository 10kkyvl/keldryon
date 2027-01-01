using System;
using System.Threading;
using System.Threading.Tasks;

namespace Keldryon.Samples
{
    // tools/unity.py queues the Godot player first on a fresh local database.
    public static class Sparks
    {
        public static async Task<MatchGetOutput> PlayAsync(int port, CancellationToken lifetime)
        {
            var account = await new PublicClient(port)
                .AuthRegisterAsync(new AuthRegisterInput("sparks_csharp"), lifetime);
            var player = new PlayerClient(port, account.Token);
            var ticket = await player.QueueJoinAsync(new QueueJoinInput("local", 60), lifetime);
            if (ticket.State != "ready" || !ticket.MatchId.HasValue)
                throw new InvalidOperationException("Start the Godot peer first.");

            long id = ticket.MatchId.Value;
            var ready = await player.MatchReadyAsync(new MatchReadyInput(id, true), lifetime);
            if (ready.SecondId != account.Id)
                throw new InvalidOperationException("Unexpected seat.");

            var read = new MatchGetInput(id);
            long next = 1;
            while (true)
            {
                var game = await player.MatchGetAsync(read, lifetime);
                if (game.State == "finished" && next == 7 && game.Version == 6 &&
                    game.WinnerId == account.Id && game.Remaining == 0)
                {
                    var logout = await player.AuthLogoutAsync(new AuthLogoutInput(), lifetime);
                    if (!logout.Revoked) throw new InvalidOperationException("Session still open.");
                    return game;
                }
                if (game.State == "playing" && game.TurnId == account.Id && game.Version == next)
                {
                    var move = new MatchMoveInput(id, next, next == 5 ? 1 : 2);
                    var result = await player.MatchMoveAsync(move, lifetime);
                    if (result.Version != next + 1) throw new InvalidOperationException("Unexpected turn.");
                    next += 2;
                }
                else if (game.State == "playing" || game.State == "ready")
                    await Task.Delay(50, lifetime);
                else
                    throw new InvalidOperationException("Unexpected match state.");
            }
        }
    }
}
