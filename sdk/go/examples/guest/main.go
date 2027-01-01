// Two independent guest sockets on a local Keldryon server. No database needed.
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
	started := time.Now()
	host, err := keldryon.OpenGuest(ctx, port)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, host.Close()) }()
	peer, err := keldryon.OpenGuest(ctx, port)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, peer.Close()) }()
	if host.ID() == peer.ID() {
		return errors.New("expected distinct guests")
	}
	if err := host.Create(ctx); err != nil {
		return err
	}
	joined, err := host.Next(ctx)
	if err != nil {
		return err
	}
	if joined.Event != "joined" {
		return errors.New("create failed")
	}
	if err := peer.Join(ctx, joined.Room); err != nil {
		return err
	}
	membership, err := peer.Next(ctx)
	if err != nil {
		return err
	}
	if membership != joined {
		return errors.New("join failed")
	}

	if err := host.Say(ctx, joined.Room, "hello"); err != nil {
		return err
	}
	expected := keldryon.GuestEvent{Event: "message", Room: joined.Room, From: host.ID(), Text: "hello"}
	for _, guest := range []*keldryon.Guest{host, peer} {
		message, err := guest.Next(ctx)
		if err != nil {
			return err
		}
		if message != expected {
			return errors.New("unexpected delivery")
		}
	}
	if os.Getenv("MEASURE_GUEST") == "1" {
		fmt.Println(time.Since(started).Microseconds())
	}
	if err := peer.Leave(ctx); err != nil {
		return err
	}
	left, err := peer.Next(ctx)
	if err != nil {
		return err
	}
	if left.Event != "left" {
		return errors.New("leave failed")
	}
	return nil
}

func main() {
	port, err := strconv.Atoi(os.Getenv("PORT"))
	if err != nil {
		fmt.Fprintln(os.Stderr, "set PORT to the local server port")
		os.Exit(1)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	err = run(ctx, port)
	cancel()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Println("guest=ok")
}
