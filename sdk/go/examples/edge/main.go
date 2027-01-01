// Read the fixture login from the launcher's private pipe.
package main

import (
	"bufio"
	"context"
	"fmt"
	k "github.com/10kkyvl/keldryon/sdk/go"
	"os"
	"strconv"
)

func require(ok bool) {
	if !ok {
		panic("unexpected edge result")
	}
}

func must[T any](value T, err error) T {
	if err != nil {
		panic("edge request failed")
	}
	return value
}

func rejected(err error, code string) {
	e, ok := err.(*k.Error)
	require(ok && e.Status == 0 && e.Code == code)
}

func main() {
	ctx := context.Background()
	input := bufio.NewScanner(os.Stdin)
	input.Split(bufio.ScanWords)
	require(input.Scan())
	name := input.Text()
	require(input.Scan())
	ca := must(os.ReadFile(os.Getenv("EDGE_CA")))
	origin := func(name string) *k.HTTPS { return must(k.NewHTTPS(os.Getenv(name), ca)) }
	a, b := origin("EDGE_A"), origin("EDGE_B")
	first, owner := os.Getenv("NODE_A"), os.Getenv("NODE_B")
	id := must(strconv.ParseFloat(os.Getenv("MATCH_ID"), 64))
	token := must(must(a.NewPublic()).AuthLogin(ctx, k.AuthLoginInput{Name: name, Secret: input.Text()})).Token
	player := must(a.NewPlayer(token))
	me := must(player.AuthMe(ctx, k.AuthMeInput{}))
	require(must(player.ProfileGet(ctx, k.ProfileGetInput{OwnerID: me.ID})).OwnerID == me.ID)

	guest := must(a.OpenGuest(ctx))
	require(guest.Create(ctx) == nil)
	require(must(guest.Next(ctx)).Event == "joined")
	require(guest.Close() == nil)

	_, err := must(origin("EDGE_BAD").NewPlayer(token)).AuthMe(ctx, k.AuthMeInput{})
	rejected(err, "transport")

	route := must(player.MatchRoute(ctx, k.MatchRouteInput{MatchID: id}))
	require(route.Node == first && route.Owner != nil && *route.Owner == owner)
	nodes := map[string]*k.HTTPS{first: a}
	move := k.MatchMoveInput{MatchID: id, Version: 0, Take: 1}
	_, err = k.RoutedMoveHTTPS(ctx, nodes, first, token, move)
	rejected(err, "unknown_node")
	nodes[owner] = b
	result := must(k.RoutedMoveHTTPS(ctx, nodes, first, token, move))
	require(result.Source == "snapshot" && result.Snapshot.Version == 1 && result.Snapshot.LastTake == 1)
	fmt.Println("edge=ok")
}
