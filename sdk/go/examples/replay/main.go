package main

import (
	"context"
	"fmt"
	"os"
	"strconv"

	"github.com/10kkyvl/keldryon/sdk/go"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func main() {
	ctx := context.Background()
	port, err := strconv.Atoi(os.Getenv("PORT"))
	check(err)
	access, err := keldryon.NewPublic(port)
	check(err)
	account, err := access.AuthRegister(ctx, keldryon.AuthRegisterInput{Name: "example_replay_go"})
	check(err)
	player, err := keldryon.NewPlayer(port, account.Token)
	check(err)
	batch, err := keldryon.PrepareBatch(keldryon.ObjectBatchInput{RequestID: keldryon.NewRequestID(),
		Puts: []keldryon.ObjectBatchInputPuts{{OwnerID: account.ID, Name: "slot", Version: 0, Data: keldryon.JSON(`{"level":1}`)}},
	})
	check(err)
	first, err := batch.Submit(ctx, player)
	check(err)
	replay, err := batch.Submit(ctx, player)
	check(err)
	slot, err := player.ObjectGet(ctx, keldryon.ObjectGetInput{OwnerID: account.ID, Name: "slot"})
	check(err)
	logout, err := player.AuthLogout(ctx, keldryon.AuthLogoutInput{})
	check(err)
	if !logout.Revoked || first.RequestID != replay.RequestID || first.Versions[0] != slot.Version || replay.Versions[0] != slot.Version || string(slot.Data) != `{"level":1}` {
		panic("unexpected receipt")
	}
	fmt.Println("replay=ok")
}
