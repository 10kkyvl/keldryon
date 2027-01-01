package keldryon

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"regexp"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
)

// Guest is one admitted socket. One reader and one writer may run concurrently.
// Calls use socket backpressure directly, with no background event queue.
// An interrupted read or write ends the connection. Call OpenGuest again for
// a fresh ticket and identity. Joining the room again is up to the caller.
type Guest struct {
	socket           *websocket.Conn
	id               int64
	room             string // owned by Next
	v2               bool
	reading, writing atomic.Bool
	stopped          atomic.Pointer[Error]
}

func (*Guest) String() string     { return "keldryon guest" }
func (g *Guest) GoString() string { return g.String() }

// GuestEvent is a joined, left, message or error packet. An error packet
// rejects one command without closing the connection.
type GuestEvent struct {
	Event string
	Room  string
	From  int64
	Text  string
	Code  string
}

var hex32 = regexp.MustCompile("^[a-f0-9]{32}$")

// OpenGuest spends one ticket on one upgrade and waits for hello. The earlier
// of the context deadline and six seconds bounds the entire admission.
func OpenGuest(ctx context.Context, port int) (*Guest, error) {
	return loopback(port).OpenGuest(ctx)
}

func (h *HTTPS) OpenGuest(ctx context.Context) (*Guest, error) {
	return h.openGuest(ctx, "/v1/ws")
}

func (h *HTTPS) openGuest(ctx context.Context, path string) (*Guest, error) {
	e, err := h.endpoint("guest", "", nil)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	status, ticket, err := e.post(ctx, "guest", nil, 32)
	if err != nil {
		return nil, err
	}
	switch {
	case status == 429 && string(ticket) == "rate_limited":
		return nil, failure(status, "rate_limited")
	case status == 429 && string(ticket) == "ticket_limit":
		return nil, failure(status, "ticket_limit")
	case status == 503 && string(ticket) == "unavailable":
		return nil, failure(status, "unavailable")
	case status != 201 || !hex32.Match(ticket):
		return nil, failure(status, "invalid_response")
	}
	guest, err := dialGuest(ctx, e, path, http.Header{"Authorization": {"Bearer " + string(ticket)}})
	if err != nil {
		return nil, err
	}
	raw, err := guest.read(ctx)
	if err != nil {
		return nil, err
	}
	hello, ok := decode[struct {
		Event string  `json:"event"`
		ID    float64 `json:"id"`
	}](raw)
	if !ok || hello.Event != "hello" || !positiveInteger(hello.ID) {
		return nil, guest.stop(failure(0, "invalid_response"))
	}
	guest.id = int64(hello.ID)
	return guest, nil
}

func dialGuest(ctx context.Context, e endpoint, path string, headers http.Header) (*Guest, error) {
	socket, resp, err := websocket.Dial(ctx, e.dest.origin+path, &websocket.DialOptions{
		HTTPClient: e.dest.client,
		HTTPHeader: headers,
	})
	if err != nil {
		if resp != nil {
			if resp.StatusCode == 429 {
				return nil, failure(429, "rate_limited")
			}
			if headers.Get("X-Keldryon-After") != "" {
				switch resp.StatusCode {
				case 400:
					return nil, failure(400, "invalid_cursor")
				case 401:
					return nil, failure(401, "invalid_resume")
				case 409:
					return nil, failure(409, "still_connected")
				case 503:
					return nil, failure(503, "unavailable")
				}
			}
			if resp.StatusCode == 401 {
				return nil, failure(401, "invalid_ticket")
			}
		}
		return nil, transport(ctx, 0)
	}
	socket.SetReadLimit(8192)
	return &Guest{socket: socket, v2: path == "/v2/ws"}, nil
}

// ID returns the socket identity assigned in hello.
func (g *Guest) ID() int64 { return g.id }

func (g *Guest) failure() error {
	if e := g.stopped.Load(); e != nil {
		return failure(e.Status, e.Code)
	}
	if g.socket == nil {
		return failure(0, "closed")
	}
	return nil
}

func (g *Guest) stop(reason *Error) error {
	if g.stopped.CompareAndSwap(nil, reason) && g.socket != nil {
		// Already reporting a terminal failure. Never expose close details.
		_ = g.socket.CloseNow()
	}
	return g.failure()
}

// Close immediately drops the transport and unblocks pending operations.
// It is safe to call repeatedly. Leave and consume left first for an acknowledgement.
func (g *Guest) Close() error {
	if g.stopped.CompareAndSwap(nil, failure(0, "closed")) && g.socket != nil {
		if g.socket.CloseNow() != nil {
			return failure(0, "transport")
		}
	}
	return nil
}

func (g *Guest) socketError(ctx context.Context, err error) error {
	if errors.Is(err, websocket.ErrMessageTooBig) {
		return g.stop(failure(0, "invalid_response"))
	}
	if g.v2 && websocket.CloseStatus(err) == 4002 {
		return g.stop(failure(0, "queue_full"))
	}
	if websocket.CloseStatus(err) == 4001 {
		return g.stop(failure(0, "session_expired"))
	}
	return g.stop(transport(ctx, 0))
}

func (g *Guest) read(ctx context.Context) ([]byte, error) {
	kind, raw, err := g.socket.Read(ctx)
	if err != nil {
		return nil, g.socketError(ctx, err)
	}
	if kind != websocket.MessageText {
		return nil, g.stop(failure(0, "invalid_response"))
	}
	return raw, g.failure()
}

// Next reads one event. Earlier messages can precede left. A message after
// left, a second hello or a packet from a different room ends the connection.
func (g *Guest) Next(ctx context.Context) (GuestEvent, error) {
	if !g.reading.CompareAndSwap(false, true) {
		return GuestEvent{}, failure(0, "busy")
	}
	defer g.reading.Store(false)
	if err := g.failure(); err != nil {
		return GuestEvent{}, err
	}
	if ctx.Err() != nil {
		return GuestEvent{}, transport(ctx, 0)
	}
	ctx, cancel := context.WithTimeout(ctx, 15*time.Minute)
	defer cancel()
	raw, err := g.read(ctx)
	if err != nil {
		return GuestEvent{}, err
	}
	next, ok := event(raw)
	if !ok || (next.Event == "message" && next.Room != g.room) {
		return GuestEvent{}, g.stop(failure(0, "invalid_response"))
	}
	switch next.Event {
	case "joined":
		g.room = next.Room
	case "left":
		g.room = ""
	}
	return next, nil
}

func event(raw []byte) (GuestEvent, bool) {
	var tag struct {
		Event string `json:"event"`
	}
	if json.Unmarshal(raw, &tag) != nil {
		return GuestEvent{}, false
	}
	switch tag.Event {
	case "left":
		_, ok := decode[struct {
			Event string `json:"event"`
		}](raw)
		return GuestEvent{Event: "left"}, ok
	case "joined":
		p, ok := decode[struct {
			Event string `json:"event"`
			Room  string `json:"room"`
		}](raw)
		return GuestEvent{Event: "joined", Room: p.Room}, ok && hex32.MatchString(p.Room)
	case "message":
		p, ok := decode[struct {
			Event string  `json:"event"`
			Room  string  `json:"room"`
			From  float64 `json:"from"`
			Text  string  `json:"text"`
		}](raw)
		return GuestEvent{Event: "message", Room: p.Room, From: int64(p.From), Text: p.Text}, ok && hex32.MatchString(p.Room) && positiveInteger(p.From)
	case "error":
		p, ok := decode[struct {
			Event string `json:"event"`
			Code  string `json:"code"`
		}](raw)
		switch p.Code {
		case "invalid_command", "invalid_text", "already_joined", "no_room", "not_member", "room_full", "room_limit", "unavailable":
			return GuestEvent{Event: "error", Code: p.Code}, ok
		}
	}
	return GuestEvent{}, false
}

type command struct {
	Op   string   `json:"op"`
	Room *string  `json:"room,omitempty"`
	Text *string  `json:"text,omitempty"`
	Seq  *float64 `json:"seq,omitempty"`
}

func (g *Guest) send(ctx context.Context, c command) error {
	if !g.writing.CompareAndSwap(false, true) {
		return failure(0, "busy")
	}
	defer g.writing.Store(false)
	if err := g.failure(); err != nil {
		return err
	}
	if ctx.Err() != nil {
		return transport(ctx, 0)
	}
	raw, err := encode(c, 4096)
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	if err := g.socket.Write(ctx, websocket.MessageText, raw); err != nil {
		return g.socketError(ctx, err)
	}
	return g.failure()
}

// Create asks to join a new room. Read the code from the joined event.
func (g *Guest) Create(ctx context.Context) error { return g.send(ctx, command{Op: "create"}) }

// Join requests membership in an existing room.
func (g *Guest) Join(ctx context.Context, room string) error {
	return g.send(ctx, command{Op: "join", Room: &room})
}

// Say sends once. The message echo indicates acceptance by the server.
func (g *Guest) Say(ctx context.Context, room, text string) error {
	return g.send(ctx, command{Op: "say", Room: &room, Text: &text})
}

// Leave asks to leave the room without ending the session.
func (g *Guest) Leave(ctx context.Context) error { return g.send(ctx, command{Op: "leave"}) }
