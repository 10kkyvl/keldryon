// Two v2 guests resume a short replay and detect an expired history window.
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

func restore(ctx context.Context, guest *keldryon.ResumableGuest) (keldryon.ResumeInfo, error) {
	for {
		info, err := guest.Resume(ctx)
		var problem *keldryon.Error
		if !errors.As(err, &problem) || problem.Code != "still_connected" {
			return info, err
		}
		// A local socket close can reach the server after the reconnect.
		select {
		case <-ctx.Done():
			return info, ctx.Err()
		case <-time.After(10 * time.Millisecond):
		}
	}
}

func run(ctx context.Context, port int) (err error) {
	host, err := keldryon.OpenResumableGuest(ctx, port)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, host.Close()) }()
	peer, err := keldryon.OpenResumableGuest(ctx, port)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, peer.Close()) }()
	id := peer.ID()
	if err = host.Create(ctx); err != nil {
		return err
	}
	joined, err := host.Next(ctx)
	if err != nil || joined.Event != "joined" || joined.Cursor != 0 || joined.Next != 1 || id == host.ID() {
		return errors.New("create failed")
	}
	room := joined.Room
	if err = peer.Join(ctx, room); err != nil {
		return err
	}
	if membership, err := peer.Next(ctx); err != nil || membership != joined {
		return errors.New("join failed")
	}

	receive := func(reader, sender *keldryon.ResumableGuest, seq, cursor int64) error {
		got, err := reader.Next(ctx)
		if err != nil {
			return err
		}
		if got.Event != "message" || got.Room != room || got.From != sender.ID() || got.Text != strconv.FormatInt(seq, 10) || got.Seq != seq || got.Cursor != cursor {
			return errors.New("unexpected delivery")
		}
		return nil
	}
	send := func(seq int64) error {
		if err := host.Say(ctx, room, strconv.FormatInt(seq, 10), seq); err != nil {
			return err
		}
		return receive(host, host, seq, seq+1)
	}
	if err = peer.Say(ctx, room, "1", 1); err != nil {
		return err
	}
	if err = receive(host, peer, 1, 1); err != nil {
		return err
	}
	// Drop the connection before the sender reads its echo.
	if err = peer.Close(); err != nil {
		return err
	}
	for seq := int64(1); seq <= 2; seq++ {
		if err = send(seq); err != nil {
			return err
		}
	}
	info, err := restore(ctx, peer)
	if err != nil || info.Gap || info.Cursor != 3 || info.Next != 2 || peer.ID() != id {
		return errors.New("resume failed")
	}
	if err = receive(peer, peer, 1, 1); err != nil {
		return err
	}
	for seq := int64(1); seq <= 2; seq++ {
		if err = receive(peer, host, seq, seq+1); err != nil {
			return err
		}
	}
	if err = peer.Say(ctx, room, "1", 1); err != nil {
		return err
	}
	if reject, err := peer.Next(ctx); err != nil || reject.Event != "error" || reject.Code != "invalid_sequence" {
		return errors.New("duplicate accepted")
	}

	if err = peer.Close(); err != nil {
		return err
	}
	for seq := int64(3); seq <= 11; seq++ {
		if err = send(seq); err != nil {
			return err
		}
	}
	info, err = restore(ctx, peer)
	if err != nil || !info.Gap || info.Cursor != 12 || info.Next != 2 || peer.ID() != id {
		return errors.New("expected a history gap")
	}
	// A game would request a full state snapshot here.
	if err = send(12); err != nil {
		return err
	}
	if err = receive(peer, host, 12, 13); err != nil {
		return err
	}
	if err = peer.Leave(ctx); err != nil {
		return err
	}
	if left, err := peer.Next(ctx); err != nil || left.Event != "left" {
		return errors.New("leave failed")
	}
	if err = peer.Close(); err != nil {
		return err
	}
	_, err = peer.Resume(ctx)
	var problem *keldryon.Error
	if !errors.As(err, &problem) || problem.Code != "invalid_resume" || problem.Status != 0 {
		return errors.New("seat retained after leave")
	}
	other, err := keldryon.OpenResumableGuest(ctx, port)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, other.Close()) }()
	if err = other.Join(ctx, room); err != nil {
		return err
	}
	switched, err := other.Next(ctx)
	if err != nil || other.ID() == id || switched.Event != "joined" || switched.Cursor != 13 || switched.Next != 1 {
		return errors.New("new guest inherited previous seat")
	}
	if err = other.Leave(ctx); err != nil {
		return err
	}
	if left, err := other.Next(ctx); err != nil || left.Event != "left" {
		return errors.New("new guest leave failed")
	}
	if err = host.Leave(ctx); err != nil {
		return err
	}
	if left, err := host.Next(ctx); err != nil || left.Event != "left" {
		return errors.New("host leave failed")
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
	fmt.Println("resume=ok")
}
