// Run once per disposable database. The in-memory store simulates a failed
// write after confirmation. Use protected durable storage in an actual game.
package main

import (
	"context"
	"errors"
	"fmt"
	"os"
	"strconv"
	"time"

	"github.com/10kkyvl/keldryon/sdk/go"
)

func run(ctx context.Context, port int) (err error) {
	public, err := keldryon.NewPublic(port)
	if err != nil {
		return err
	}
	account, err := public.AuthRegister(ctx, keldryon.AuthRegisterInput{Name: "example_rotate_go"})
	if err != nil {
		return err
	}
	saved := keldryon.Credentials{AuthRegisterOutput: account}
	writes := 0
	save := func(record keldryon.Credentials) error {
		writes++
		if writes == 2 {
			return errors.New("simulated interruption")
		}
		saved = record
		return nil
	}
	_, _, err = keldryon.RotateSecret(ctx, port, saved, save)
	var failure *keldryon.Error
	if !errors.As(err, &failure) || failure.Code != "storage" || writes != 2 ||
		saved.Next == "" || saved.AuthRegisterOutput != account {
		return errors.New("expected the pending proposal to survive")
	}
	pending := saved
	current, changed, err := keldryon.ResumeRotation(ctx, port, pending, save)
	if err != nil {
		return err
	}
	if !changed || current != saved || current.Next != "" ||
		current.Secret != pending.Next || current.Token == account.Token {
		return errors.New("rotation was not recovered")
	}
	player, err := keldryon.NewPlayer(port, current.Token)
	if err != nil {
		return err
	}
	defer func() {
		logout, cause := player.AuthLogout(context.Background(), keldryon.AuthLogoutInput{})
		if cause == nil && !logout.Revoked {
			cause = errors.New("session still active")
		}
		err = errors.Join(err, cause)
	}()
	me, err := player.AuthMe(ctx, keldryon.AuthMeInput{})
	if err != nil {
		return err
	}
	if me.ID != account.ID || me.Name != account.Name {
		return errors.New("recovered a different account")
	}
	// Only this disposable player can have an extra session from the lost
	// confirmation. A game must let its user choose any sessions to revoke.
	sessions, err := player.AuthSessions(ctx, keldryon.AuthSessionsInput{})
	if err != nil {
		return err
	}
	if len(sessions.Sessions) != 2 || sessions.Sessions[0].Current == sessions.Sessions[1].Current {
		return errors.New("expected only the confirmation and recovery sessions")
	}
	for _, session := range sessions.Sessions {
		if !session.Current {
			revoked, err := player.AuthRevoke(ctx, keldryon.AuthRevokeInput{ID: session.ID})
			if err != nil {
				return err
			}
			if !revoked.Revoked {
				return errors.New("unused session still active")
			}
		}
	}
	return nil
}

func main() {
	port, err := strconv.Atoi(os.Getenv("PORT"))
	if err != nil {
		fmt.Fprintln(os.Stderr, "set PORT to the local server port")
		os.Exit(1)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	err = run(ctx, port)
	cancel()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Println("rotation=ok")
}
