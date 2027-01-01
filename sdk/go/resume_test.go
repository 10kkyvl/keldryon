package keldryon

import (
	"context"
	"fmt"
	"net/http"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestResumeKeepsLastReadCursorAndPrivateProof(t *testing.T) {
	room := strings.Repeat("a", 32)
	first, second := strings.Repeat("b", 32), strings.Repeat("c", 32)
	var calls atomic.Int32
	port := listen(t, func(w http.ResponseWriter, r *http.Request) {
		step := calls.Add(1)
		expected, after := first, "7"
		if step == 3 {
			expected, after = second, "8"
		}
		if r.RequestURI != "/v2/ws" || r.Header.Get("Authorization") != "Resume "+expected || r.Header.Get("X-Keldryon-After") != after {
			t.Error("unexpected resume request")
		}
		if step == 1 {
			http.Error(w, "private", 409)
			return
		}
		socket, err := websocket.Accept(w, r, nil)
		if err != nil {
			t.Error("upgrade failed")
			return
		}
		defer socket.CloseNow()
		ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
		defer cancel()
		// Second successful upgrade must issue a different proof.
		reply(t, ctx, socket, fmt.Sprintf(`{"event":"resumed","id":5,"room":"%s","resume":"%s","cursor":9,"next":2,"gap":false}`, room, second))
		if step == 2 {
			reply(t, ctx, socket, fmt.Sprintf(`{"event":"message","room":"%s","from":5,"seq":1,"text":"accepted","cursor":8}`, room))
		}
	})
	g := &ResumableGuest{&resumable{guest: &Guest{id: 5}, dest: *loopback(port), room: room, proof: first, cursor: 7, next: 1}}
	ctx := t.Context()
	_, err := g.Resume(ctx)
	requireCode(t, err, 409, "still_connected")
	info, err := g.Resume(ctx)
	if err != nil || info != (ResumeInfo{Cursor: 9, Next: 2}) {
		t.Fatal("expected replay", err)
	}
	defer g.Close()
	event, err := g.Next(ctx)
	if err != nil || event.Cursor != 8 || event.From != 5 {
		t.Fatal("own echo lost", err)
	}
	if err = g.Close(); err != nil {
		t.Fatal(err)
	}
	_, err = g.Resume(ctx)
	requireCode(t, err, 0, "invalid_response")
	if calls.Load() != 3 || strings.Contains(fmt.Sprintf("%v %+v %#v %v", g, g, *g, err), second) {
		t.Fatal("unexpected retry or disclosed proof")
	}
}

func TestResumableRejectsOutOfOrderPackets(t *testing.T) {
	room := strings.Repeat("d", 32)
	g := &resumable{guest: &Guest{id: 1}, room: room, cursor: 4, next: 2}
	for _, packet := range []string{
		`{"event":"message","room":"%s","from":1,"seq":1,"text":"old","cursor":5}`,
		`{"event":"message","room":"%s","from":1,"seq":2,"text":"skip","cursor":6}`,
		`{"event":"message","room":"%s","from":1,"seq":2,"text":"bad","cursor":5,"cursor":5}`,
	} {
		if _, ok := g.accept([]byte(fmt.Sprintf(packet, room))); ok || g.cursor != 4 || g.next != 2 {
			t.Fatal("malformed replay changed the cursor")
		}
	}
}
