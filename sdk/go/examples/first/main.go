// Complete a Sparks game on an empty disposable database. Both logins are temporary.
package main

import (
	"context"
	"fmt"
	"os"
	"strconv"
	"time"

	k "github.com/10kkyvl/keldryon/sdk/go"
)

func must[T any](value T, err error) T {
	if err != nil {
		panic("local request failed")
	}
	return value
}

func main() {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	started := time.Now()
	port := must(strconv.Atoi(os.Getenv("PORT")))
	access := must(k.NewPublic(port))
	players := make([]*k.PlayerClient, 2)
	var winner float64
	var ticket k.QueueJoinOutput
	for i := range players {
		account := must(access.AuthRegister(ctx, k.AuthRegisterInput{Name: fmt.Sprintf("first_demo_%d", i)}))
		players[i] = must(k.NewPlayer(port, account.Token))
		winner = account.ID
		ticket = must(players[i].QueueJoin(ctx, k.QueueJoinInput{Region: "local", TurnSeconds: 300}))
	}
	if ticket.MatchID == nil {
		panic("missing match")
	}
	id := *ticket.MatchID
	for _, player := range players {
		must(player.MatchReady(ctx, k.MatchReadyInput{MatchID: id, Accept: true}))
	}
	var state k.MatchMoveOutput
	for turn, take := range []float64{3, 2, 3, 2, 1, 1} {
		state = must(players[turn%2].MatchMove(ctx, k.MatchMoveInput{MatchID: id, Version: float64(turn), Take: take}))
		if state.Version != float64(turn+1) {
			panic("move missing")
		}
		if turn == 0 {
			fmt.Println(time.Since(started).Microseconds())
		}
	}
	if state.State != "finished" || state.WinnerID == nil || *state.WinnerID != winner {
		panic("unexpected winner")
	}
	for i, player := range players {
		if must(player.WalletGet(ctx, k.WalletGetInput{})).Coins != float64(10*i) {
			panic("unexpected balance")
		}
	}
	fmt.Println("first=ok")
}
