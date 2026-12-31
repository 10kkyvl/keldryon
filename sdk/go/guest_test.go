package keldryon

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

const hello = `{"event":"hello","id":1}`

func mockGuest(t *testing.T, serve func(context.Context, *websocket.Conn, int32)) int {
	t.Helper()
	// httptest.Server.Close does not wait for upgraded sockets.
	var handlers sync.WaitGroup
	t.Cleanup(handlers.Wait)
	var issued, upgraded atomic.Int32
	return listen(t, func(w http.ResponseWriter, r *http.Request) {
		switch r.RequestURI {
		case "/v1/guest":
			if r.Method != "POST" || r.Header.Get("Authorization") != "" || r.ContentLength != 0 {
				t.Error("bad ticket request")
			}
			w.WriteHeader(201)
			fmt.Fprintf(w, "%032x", issued.Add(1))
		case "/v1/ws":
			handlers.Add(1)
			defer handlers.Done()
			number := upgraded.Add(1)
			if r.Method != "GET" || r.Header.Get("Authorization") != fmt.Sprintf("Bearer %032x", number) || number != issued.Load() {
				t.Error("missing or reused admission ticket")
			}
			socket, err := websocket.Accept(w, r, nil)
			if err != nil {
				t.Error("upgrade failed")
				return
			}
			defer socket.CloseNow()
			ctx, cancel := context.WithTimeout(t.Context(), 3*time.Second)
			defer cancel()
			serve(ctx, socket, number)
		default:
			t.Error("unexpected path")
		}
	})
}

func reply(t *testing.T, ctx context.Context, socket *websocket.Conn, body string) {
	t.Helper()
	if socket.Write(ctx, websocket.MessageText, []byte(body)) != nil {
		t.Error("event write failed")
	}
}

func TestGuestDeliveryAndDeparture(t *testing.T) {
	room := strings.Repeat("a", 32)
	message := `{"event":"message","room":"` + room + `","from":2,"text":"hello"}`
	port := mockGuest(t, func(ctx context.Context, socket *websocket.Conn, _ int32) {
		reply(t, ctx, socket, hello)
		for _, step := range []struct{ command, event string }{
			{`{"op":"create"}`, `{"event":"joined","room":"` + room + `"}`},
			{`{"op":"join","room":"` + room + `"}`, `{"event":"error","code":"already_joined"}`},
			{`{"op":"say","room":"` + room + `","text":"hello"}`, message},
			{`{"op":"leave"}`, `{"event":"left"}`},
		} {
			kind, body, err := socket.Read(ctx)
			if err != nil || kind != websocket.MessageText || string(body) != step.command {
				t.Error("unexpected guest command")
				return
			}
			reply(t, ctx, socket, step.event)
		}
		reply(t, ctx, socket, message)
	})
	ctx := t.Context()
	guest, err := OpenGuest(ctx, port)
	if err != nil {
		t.Fatal(err)
	}
	defer guest.Close()
	if guest.ID() != 1 {
		t.Fatal("unexpected guest id")
	}
	cancelled, cancel := context.WithCancel(ctx)
	cancel()
	requireCode(t, guest.Create(cancelled), 0, "cancelled")
	_, err = guest.Next(cancelled)
	requireCode(t, err, 0, "cancelled")
	requireCode(t, guest.Say(ctx, room, strings.Repeat("🎮", 1024)), 0, "invalid_input")
	for _, step := range []struct {
		send func() error
		want GuestEvent
	}{
		{func() error { return guest.Create(ctx) }, GuestEvent{Event: "joined", Room: room}},
		{func() error { return guest.Join(ctx, room) }, GuestEvent{Event: "error", Code: "already_joined"}},
		{func() error { return guest.Say(ctx, room, "hello") }, GuestEvent{Event: "message", Room: room, From: 2, Text: "hello"}},
		{func() error { return guest.Leave(ctx) }, GuestEvent{Event: "left"}},
	} {
		if err := step.send(); err != nil {
			t.Fatal(err)
		}
		got, err := guest.Next(ctx)
		if err != nil || got != step.want {
			t.Fatal("unexpected guest event", err)
		}
	}
	_, err = guest.Next(ctx)
	requireCode(t, err, 0, "invalid_response")
	requireCode(t, guest.Create(ctx), 0, "invalid_response")
}

func TestGuestExplicitReconnect(t *testing.T) {
	port := mockGuest(t, func(ctx context.Context, socket *websocket.Conn, number int32) {
		reply(t, ctx, socket, fmt.Sprintf(`{"event":"hello","id":%d}`, number))
		if number == 1 {
			socket.Close(4001, "private close reason")
		} else {
			socket.Read(ctx) // Wait for the client to close.
		}
	})
	first, err := OpenGuest(t.Context(), port)
	if err != nil {
		t.Fatal(err)
	}
	_, err = first.Next(t.Context())
	requireCode(t, err, 0, "session_expired")
	if strings.Contains(err.Error(), "private") {
		t.Fatal("leaked close reason")
	}
	requireCode(t, first.Leave(t.Context()), 0, "session_expired")
	second, err := OpenGuest(t.Context(), port)
	if err != nil {
		t.Fatal(err)
	}
	if first.ID() == second.ID() {
		t.Fatal("identity reused")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	result := make(chan error, 1)
	go func() {
		_, err := second.Next(ctx)
		result <- err
	}()
	for !second.reading.Load() {
		if ctx.Err() != nil {
			t.Fatal("reader did not start")
		}
		runtime.Gosched()
	}
	_, err = second.Next(ctx)
	requireCode(t, err, 0, "busy")
	if second.Close() != nil || second.Close() != nil {
		t.Fatal("close failed")
	}
	requireCode(t, <-result, 0, "closed")
}

func TestGuestAdmission(t *testing.T) {
	for _, tc := range []struct {
		status     int
		body, code string
	}{
		{429, "ticket_limit", "ticket_limit"},
		{503, "unavailable", "unavailable"},
		{201, strings.Repeat("a", 33), "invalid_response"},
		{201, strings.Repeat("A", 32), "invalid_response"},
	} {
		port := listen(t, func(w http.ResponseWriter, r *http.Request) {
			w.WriteHeader(tc.status)
			io.WriteString(w, tc.body)
		})
		_, err := OpenGuest(t.Context(), port)
		requireCode(t, err, tc.status, tc.code)
	}
	for _, status := range []int{401, 307} {
		var requests atomic.Int32
		port := listen(t, func(w http.ResponseWriter, r *http.Request) {
			requests.Add(1)
			switch r.RequestURI {
			case "/v1/guest":
				w.WriteHeader(201)
				io.WriteString(w, strings.Repeat("a", 32))
			case "/v1/ws":
				w.Header().Set("Location", "/other")
				w.WriteHeader(status)
			default:
				t.Error("upgrade redirect followed")
			}
		})
		_, err := OpenGuest(t.Context(), port)
		if status == 401 {
			requireCode(t, err, 401, "invalid_ticket")
		} else {
			requireCode(t, err, 0, "transport")
		}
		if requests.Load() != 2 {
			t.Fatal("unexpected retry")
		}
	}
}

func TestGuestRejectsInvalidPackets(t *testing.T) {
	for _, packet := range []string{hello, `{"event":"left","extra":null}`, `{"event":"error","code":"secret"}`,
		`{"event":"joined","room":"R"}`, `{"event":"message","room":"` + strings.Repeat("a", 32) + `","from":0,"text":"x"}`} {
		if _, ok := event([]byte(packet)); ok {
			t.Error("invalid event accepted")
		}
	}
	for _, packet := range []string{`{"event":"left"}`, `{"event":"hello","id":1.5}`, `{"event":"hello","id":1,"id":2}`} {
		port := mockGuest(t, func(ctx context.Context, socket *websocket.Conn, _ int32) {
			reply(t, ctx, socket, packet)
		})
		_, err := OpenGuest(t.Context(), port)
		requireCode(t, err, 0, "invalid_response")
	}
}
