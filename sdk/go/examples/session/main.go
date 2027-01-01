// tools/player_session.py stands in for the game's account UI on a private pipe.
package main

import (
	"bufio"
	"context"
	"fmt"
	"os"
	"strconv"
	"strings"

	k "github.com/10kkyvl/keldryon/sdk/go"
)

func must[T any](value T, err error) T {
	if err != nil {
		panic(err)
	}
	return value
}

func require(ok bool) {
	if !ok {
		panic("unexpected session state")
	}
}

func denied(err error) {
	failure, ok := err.(*k.Error)
	require(ok && failure.Status == 401 && failure.Code == "unauthorized")
}

func main() {
	ctx := context.Background()
	port := must(strconv.Atoi(os.Getenv("PORT")))
	input := bufio.NewScanner(os.Stdin)
	next := func() string {
		require(input.Scan())
		return input.Text()
	}

	previous := play(ctx, port, next)
	player := must(k.NewPlayer(port, next()))
	require(must(player.AuthMe(ctx, k.AuthMeInput{})).ID != previous)
	_, err := player.ProfileGet(ctx, k.ProfileGetInput{OwnerID: previous})
	failure, ok := err.(*k.Error)
	require(ok && failure.Status == 403 && failure.Code == "forbidden")
	require(must(player.WalletGet(ctx, k.WalletGetInput{})).Coins == 0)
	require(len(must(player.NotificationList(ctx, k.NotificationListInput{})).Notifications) == 0)
	require(must(player.AuthLogout(ctx, k.AuthLogoutInput{})).Revoked)
	_, err = player.AuthMe(ctx, k.AuthMeInput{})
	denied(err)
	fmt.Println("session=ok")
}

func play(ctx context.Context, port int, next func() string) float64 {
	access := must(k.NewPublic(port))
	fmt.Println("ready")
	matchID := must(strconv.ParseFloat(next(), 64))
	player := must(k.NewPlayer(port, next()))
	me := must(player.AuthMe(ctx, k.AuthMeInput{}))
	confirmedLogin := func() (k.AuthLoginOutput, error) {
		secret, ok := strings.CutPrefix(next(), "resume ")
		if !ok {
			panic("login cancelled")
		}
		return access.AuthLogin(ctx, k.AuthLoginInput{Name: me.Name, Secret: secret})
	}
	saved := must(player.ProfilePut(ctx, k.ProfilePutInput{OwnerID: me.ID, Version: 0, Data: k.JSON(`{"level":1}`)}))
	win := must(player.MatchMove(ctx, k.MatchMoveInput{MatchID: matchID, Version: 4, Take: 3}))
	require(win.WinnerID != nil && *win.WinnerID == me.ID)
	fmt.Println("saved")

	for count, operation := range []string{"save", "wait"} {
		require(next() == operation)
		var err error
		if operation == "save" {
			_, err = player.ProfilePut(ctx, k.ProfilePutInput{OwnerID: me.ID, Version: saved.Version, Data: k.JSON(`{"level":2}`)})
		} else {
			_, err = player.NotificationWait(ctx, k.NotificationWaitInput{After: 0})
		}
		denied(err)
		fmt.Println("signed-out")
		login := must(confirmedLogin())
		require(login.ID == me.ID)
		player = must(k.NewPlayer(port, login.Token))
		require(must(player.AuthMe(ctx, k.AuthMeInput{})).ID == me.ID)
		// Read a fresh view. No replay of the save or winning move.
		profile := must(player.ProfileGet(ctx, k.ProfileGetInput{OwnerID: me.ID}))
		require(profile.OwnerID == me.ID && profile.Version == saved.Version && string(profile.Data) == `{"level":1}`)
		result := must(player.MatchGet(ctx, k.MatchGetInput{MatchID: matchID}))
		require(result.WinnerID != nil && *result.WinnerID == me.ID && result.Version == 5)
		require(must(player.WalletGet(ctx, k.WalletGetInput{})).Coins == 10)
		require(len(must(player.NotificationList(ctx, k.NotificationListInput{})).Notifications) == count)
		fmt.Println("restored")
	}

	require(next() == "read")
	_, err := player.AuthMe(ctx, k.AuthMeInput{})
	denied(err)
	fmt.Println("signed-out")
	_, err = confirmedLogin()
	denied(err)
	fmt.Println("denied")
	return me.ID
}
