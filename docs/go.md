# Connect a game with Go

For a networked game, configure [HTTPS, WSS and trusted node addresses](gateway.md). Numeric port examples run on loopback.

For a separate project, [install an SDK from GitHub](packages.md). The steps below use the source checkout.

Use Go 1.26 and the [module in this checkout](https://github.com/10kkyvl/keldryon/tree/main/sdk/go). For a separate game with a `go.mod` file alongside a sibling `keldryon` checkout, run the following in the game directory. Commit the replacement only if the team uses that layout.

```sh
go mod edit -replace=github.com/10kkyvl/keldryon/sdk/go=../keldryon/sdk/go
go get github.com/10kkyvl/keldryon/sdk/go
```

## Read a profile

First run `cargo build --locked` and `python3 -B tools/examples.py --sdk go` from the Keldryon root with the [database tools](clients.md). Expect `go level=1`. In a game use the token and ID from `NewPublic(port)` followed by `AuthLogin`.

```go
package game

import (
    "context"
    "github.com/10kkyvl/keldryon/sdk/go"
)

func Load(ctx context.Context, port int, account keldryon.AuthLoginOutput) (keldryon.ProfileGetOutput, error) {
    player, err := keldryon.NewPlayer(port, account.Token)
    if err != nil {
        return keldryon.ProfileGetOutput{}, err
    }
    return player.ProfileGet(ctx, keldryon.ProfileGetInput{OwnerID: account.ID})
}
```

Use `keldryon.Ptr(false)` for an explicit optional false. Use `keldryon.JSON` for raw JSON. Inspect `*keldryon.Error` for status and code. Keep `NewAdmin` and `NewServer` in trusted processes. After a lost reply use the same prepared `PrepareBatch` or `PrepareReservation` value with `Submit`. Before the first call, persist the input and its `NewRequestID()`.

## Test guest events

Run `python3 -B tools/examples.py --guest go` without PostgreSQL. Expect `go guest=ok`. Use `OpenGuest(ctx, port)`, `Create`, `Join`, `Say`, `Leave` and one reader calling `Next(ctx)`. Cancelling active socket I/O ends that connection. Call `Close` and open a fresh guest. The server allows 60 seconds of inactivity.

Use `RotateSecret` with an atomic save callback. If a local credential record has a nonempty `Next`, call `ResumeRotation` with it before attempting a new change. See [recovery](auth.md).

## Resume a guest after a short disconnect

Run `python3 -B tools/examples.py --resume go` from the project root after building the server. The [two-client example](https://github.com/10kkyvl/keldryon/blob/main/sdk/go/examples/resume/main.go) prints `go resume=ok` through the runner. It needs no PostgreSQL.

1. Open both guests with `OpenResumableGuest(ctx, port)`. Create or join a v2 room and read `joined` with `Next(ctx)`. Send `Say(ctx, room, text, seq)` starting at `joined.Next` (1). Advance the sequence on your own echo. A duplicate returns `invalid_sequence`.
2. After a disconnect, stop the reader and writer. Keep the same guest object and call `Resume(ctx)` within 15 seconds on the original server. The SDK keeps the one-use proof private. Retry `still_connected` briefly while the old socket closes. On `invalid_resume`, start a fresh guest and join again if the room still exists.
3. Use `info.Next` as your next send sequence. If `info.Gap` is false, read any missing events through `info.Cursor` with `Next(ctx)`. If true, request a full snapshot from the game before applying new events. The room keeps at most eight events and 12 KiB of history.
4. To give up the seat, call `Leave(ctx)`, read through `left`, then call `Close()`. Closing the socket alone allows a short return. The original session deadline still applies. The seat cannot survive a server restart.

## Play an Arena match

Run the [Go example](../sdk/go/examples/arena/main.go) with Node 26 as the opponent and [PostgreSQL 16 tools](clients.md). From the repository root after `cargo build --locked`, run `python3 -B tools/arena_clients.py go`. Expect `go + ts worker arena=ok`. The launcher swaps lanes, checks both API clocks and removes its temporary database.

After [dispatch](dispatch.md), pass your `player.ArenaTicket` response and a trusted `map[string]int` of loopback ports to `keldryon.OpenArena(ctx, id, ticket, ports)`. Defer `arena.Close()`. Read `arena.Next(ctx)`, call `arena.Send(ctx, true)` and continue reading until `Terminal`. Check `WinnerID` and use `player.MatchGet` after settlement for the recorded winner.

For [resumable play](arena.md), call `keldryon.OpenActiveArena(ctx, port, token, id)` and wait for `*state.Ready`. Pass the next number from your seat to `arena.SendAt(ctx, true, seq)`. A cancelled read gives `cancelled`, a disconnect gives `transport` and an expired ticket window gives `ticket_expired` at the RPC.
