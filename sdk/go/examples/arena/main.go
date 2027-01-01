package main

import (
	"bufio"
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
	input := bufio.NewScanner(os.Stdin)
	if !input.Scan() {
		panic("Missing session")
	}
	port, err := strconv.Atoi(os.Getenv("PORT"))
	check(err)
	id, err := strconv.ParseFloat(os.Getenv("MATCH_ID"), 64)
	check(err)
	player, err := keldryon.NewPlayer(port, input.Text())
	check(err)
	var arena *keldryon.Arena
	if os.Getenv("ACTIVE") == "1" {
		arena, err = keldryon.OpenActiveArena(ctx, port, input.Text(), id)
	} else {
		worker, e := strconv.Atoi(os.Getenv("ARENA_PORT"))
		check(e)
		ticket, e := player.ArenaTicket(ctx, keldryon.ArenaTicketInput{MatchID: id})
		check(e)
		arena, err = keldryon.OpenArena(ctx, id, ticket, map[string]int{"local": worker})
	}
	check(err)
	defer arena.Close()
	run := os.Getenv("RUN") == "1"
	for {
		state, err := arena.Next(ctx)
		check(err)
		if state.Terminal {
			pair, err := player.MatchGet(ctx, keldryon.MatchGetInput{MatchID: id})
			check(err)
			if state.WinnerID == nil || *state.WinnerID != pair.FirstID || state.Positions[0] != 10 || state.Positions[1] != 0 {
				panic("Unexpected race result")
			}
			break
		}
		if state.Accepted != nil {
			seq := (*state.Accepted)[int(*state.Seat)] + 1
			if *state.Ready && (seq == 1 || *state.Mode == "turn" && run) {
				check(arena.SendAt(ctx, run, seq))
			}
		} else if state.Ticks == 0 {
			check(arena.Send(ctx, run))
		}
	}
	fmt.Println("arena=ok")
}
