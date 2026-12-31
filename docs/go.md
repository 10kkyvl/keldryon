# Connect a game with Go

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
