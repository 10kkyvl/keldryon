// Run once per disposable database. Registration creates a persistent player.
// This example discards its secret. A real game must save it securely.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"strconv"
	"time"

	"github.com/10kkyvl/keldryon/sdk/go"
)

func run(ctx context.Context, port int) (level int, err error) {
	public, err := keldryon.NewPublic(port)
	if err != nil {
		return 0, err
	}
	account, err := public.AuthRegister(ctx, keldryon.AuthRegisterInput{Name: "example_sdk_go"})
	if err != nil {
		return 0, err
	}
	player, err := keldryon.NewPlayer(port, account.Token)
	if err != nil {
		return 0, err
	}
	defer func() {
		logout, cause := player.AuthLogout(context.Background(), keldryon.AuthLogoutInput{})
		if cause == nil && !logout.Revoked {
			cause = errors.New("session still active")
		}
		err = errors.Join(err, cause)
	}()

	saved, err := player.ProfilePut(ctx, keldryon.ProfilePutInput{
		OwnerID: account.ID, Version: 0, Data: keldryon.JSON(`{"level":1}`),
	})
	if err != nil {
		return 0, err
	}
	profile, err := player.ProfileGet(ctx, keldryon.ProfileGetInput{OwnerID: account.ID})
	if err != nil {
		return 0, err
	}
	var data struct {
		Level int `json:"level"`
	}
	if saved.OwnerID != account.ID || profile.OwnerID != account.ID ||
		saved.Version <= 0 || profile.Version != saved.Version ||
		json.Unmarshal(profile.Data, &data) != nil || data.Level != 1 {
		return 0, errors.New("unexpected saved profile")
	}
	return data.Level, nil
}

func main() {
	port, err := strconv.Atoi(os.Getenv("PORT"))
	if err != nil {
		fmt.Fprintln(os.Stderr, "set PORT to the local server port")
		os.Exit(1)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	level, err := run(ctx, port)
	cancel()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Printf("level=%d\n", level)
}
