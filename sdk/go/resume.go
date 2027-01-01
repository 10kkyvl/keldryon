package keldryon

import (
	"context"
	"encoding/json"
	"net/http"
	"strconv"
	"sync"
	"time"
)

// ResumableGuest opts into v2. One reader and one writer can operate at
// once. Stop both and close the socket before calling Resume.
type ResumableGuest struct{ *resumable }

type resumable struct {
	mu           sync.RWMutex
	guest        *Guest
	dest         HTTPS
	room, proof  string
	cursor, next int64
}

func (ResumableGuest) String() string     { return "keldryon resumable guest" }
func (g ResumableGuest) GoString() string { return g.String() }

// ResumableEvent exposes sequence numbers without the private resume proof.
// Joined supplies the initial room cursor and the first sequence to send.
type ResumableEvent struct {
	GuestEvent
	Cursor, Seq, Next int64
}

func (ResumableEvent) String() string     { return "keldryon room event" }
func (e ResumableEvent) GoString() string { return e.String() }

// ResumeInfo reports the room's latest cursor and the next accepted send
// sequence. A gap requires a new game snapshot instead of replay.
type ResumeInfo struct {
	Cursor, Next int64
	Gap          bool
}

// OpenResumableGuest admits a fresh v2 guest with a private one-use ticket.
func OpenResumableGuest(ctx context.Context, port int) (*ResumableGuest, error) {
	return loopback(port).OpenResumableGuest(ctx)
}

func (h *HTTPS) OpenResumableGuest(ctx context.Context) (*ResumableGuest, error) {
	guest, err := h.openGuest(ctx, "/v2/ws")
	if err != nil {
		return nil, err
	}
	return &ResumableGuest{&resumable{guest: guest, dest: *h}}, nil
}

func (g *ResumableGuest) ID() int64 {
	if g.resumable == nil {
		return 0
	}
	g.mu.RLock()
	defer g.mu.RUnlock()
	return g.guest.ID()
}

// Close disconnects without leaving the room. Read left before Close to
// release membership immediately.
func (g *ResumableGuest) Close() error {
	if g.resumable == nil {
		return nil
	}
	g.mu.RLock()
	defer g.mu.RUnlock()
	return g.guest.Close()
}

func (g *ResumableGuest) send(ctx context.Context, cmd command) error {
	if g.resumable == nil {
		return failure(0, "closed")
	}
	g.mu.RLock()
	defer g.mu.RUnlock()
	return g.guest.send(ctx, cmd)
}

func (g *ResumableGuest) Create(ctx context.Context) error { return g.send(ctx, command{Op: "create"}) }
func (g *ResumableGuest) Join(ctx context.Context, room string) error {
	return g.send(ctx, command{Op: "join", Room: &room})
}
func (g *ResumableGuest) Leave(ctx context.Context) error { return g.send(ctx, command{Op: "leave"}) }

// Say sends exactly once. Increment seq only after confirming acceptance.
func (g *ResumableGuest) Say(ctx context.Context, room, text string, seq int64) error {
	if seq < 1 || seq > maxNumber {
		return failure(0, "invalid_input")
	}
	return g.send(ctx, command{Op: "say", Room: &room, Text: &text, Seq: Ptr(float64(seq))})
}

// Resume makes a single attempt on the original destination. If the old
// connection is still being released, retry still_connected within the reserve.
func (g *ResumableGuest) Resume(ctx context.Context) (ResumeInfo, error) {
	if g.resumable == nil {
		return ResumeInfo{}, failure(0, "invalid_resume")
	}
	if !g.mu.TryLock() {
		return ResumeInfo{}, failure(0, "busy")
	}
	defer g.mu.Unlock()
	if g.proof == "" {
		return ResumeInfo{}, failure(0, "invalid_resume")
	}
	if g.guest.failure() == nil {
		return ResumeInfo{}, failure(0, "still_connected")
	}
	e, err := g.dest.endpoint("guest", "", nil)
	if err != nil {
		return ResumeInfo{}, err
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	socket, err := dialGuest(ctx, e, "/v2/ws", http.Header{
		"Authorization":    {"Resume " + g.proof},
		"X-Keldryon-After": {strconv.FormatInt(g.cursor, 10)},
	})
	if err != nil {
		return ResumeInfo{}, err
	}
	raw, err := socket.read(ctx)
	if err != nil {
		return ResumeInfo{}, err
	}
	p, ok := decode[struct {
		Event  string  `json:"event"`
		ID     float64 `json:"id"`
		Room   string  `json:"room"`
		Resume string  `json:"resume"`
		Cursor float64 `json:"cursor"`
		Next   float64 `json:"next"`
		Gap    bool    `json:"gap"`
	}](raw)
	delta := int64(p.Cursor) - g.cursor
	if !ok || p.Event != "resumed" || p.ID != float64(g.guest.id) || p.Room != g.room ||
		!hex32.MatchString(p.Resume) || p.Resume == g.proof || p.Cursor != float64(int64(p.Cursor)) ||
		delta < 0 || (!p.Gap && delta > 8) || (p.Gap && delta == 0) || !positiveInteger(p.Next) ||
		int64(p.Next) < g.next || int64(p.Next) > g.next+delta {
		return ResumeInfo{}, socket.stop(failure(0, "invalid_response"))
	}
	socket.id = g.guest.id
	g.guest = socket
	g.proof = p.Resume
	// Without a gap advance only as each replayed event reaches Next.
	if p.Gap {
		g.cursor, g.next = int64(p.Cursor), int64(p.Next)
	}
	return ResumeInfo{int64(p.Cursor), int64(p.Next), p.Gap}, nil
}

// Next returns one replayed or live event in cursor order.
func (g *ResumableGuest) Next(ctx context.Context) (ResumableEvent, error) {
	if g.resumable == nil {
		return ResumableEvent{}, failure(0, "closed")
	}
	g.mu.RLock()
	defer g.mu.RUnlock()
	socket := g.guest
	if !socket.reading.CompareAndSwap(false, true) {
		return ResumableEvent{}, failure(0, "busy")
	}
	defer socket.reading.Store(false)
	if err := socket.failure(); err != nil {
		return ResumableEvent{}, err
	}
	if ctx.Err() != nil {
		return ResumableEvent{}, transport(ctx, 0)
	}
	ctx, cancel := context.WithTimeout(ctx, 15*time.Minute)
	defer cancel()
	raw, err := socket.read(ctx)
	if err != nil {
		return ResumableEvent{}, err
	}
	packet, ok := g.accept(raw)
	if !ok {
		return ResumableEvent{}, socket.stop(failure(0, "invalid_response"))
	}
	return packet, nil
}

func (g *resumable) accept(raw []byte) (ResumableEvent, bool) {
	var tag struct {
		Event string `json:"event"`
	}
	if json.Unmarshal(raw, &tag) != nil {
		return ResumableEvent{}, false
	}
	switch tag.Event {
	case "joined":
		p, ok := decode[struct {
			Event  string  `json:"event"`
			Room   string  `json:"room"`
			Resume string  `json:"resume"`
			Cursor float64 `json:"cursor"`
			Next   float64 `json:"next"`
		}](raw)
		if ok && g.room == "" && hex32.MatchString(p.Room) && hex32.MatchString(p.Resume) &&
			p.Cursor >= 0 && p.Cursor == float64(int64(p.Cursor)) && p.Next == 1 {
			g.room, g.proof, g.cursor, g.next = p.Room, p.Resume, int64(p.Cursor), 1
			return ResumableEvent{GuestEvent: GuestEvent{Event: "joined", Room: p.Room}, Cursor: g.cursor, Next: 1}, true
		}
	case "message":
		p, ok := decode[struct {
			Event  string  `json:"event"`
			Room   string  `json:"room"`
			From   float64 `json:"from"`
			Text   string  `json:"text"`
			Seq    float64 `json:"seq"`
			Cursor float64 `json:"cursor"`
		}](raw)
		if ok && g.room != "" && p.Room == g.room && positiveInteger(p.From) && positiveInteger(p.Seq) &&
			p.Cursor == float64(g.cursor+1) && len(p.Text) > 0 && len(p.Text) <= 1024 {
			if int64(p.From) == g.guest.id {
				if int64(p.Seq) != g.next {
					return ResumableEvent{}, false
				}
				g.next++
			}
			g.cursor++
			return ResumableEvent{GuestEvent: GuestEvent{Event: "message", Room: p.Room, From: int64(p.From), Text: p.Text}, Cursor: g.cursor, Seq: int64(p.Seq)}, true
		}
	case "error", "left":
		if p, ok := event(raw); ok {
			if p.Event == "left" {
				g.room, g.proof, g.cursor, g.next = "", "", 0, 0
			}
			return ResumableEvent{GuestEvent: p}, true
		}
		p, ok := decode[struct {
			Event string `json:"event"`
			Code  string `json:"code"`
		}](raw)
		if ok && p.Event == "error" && p.Code == "invalid_sequence" {
			return ResumableEvent{GuestEvent: GuestEvent{Event: p.Event, Code: p.Code}}, true
		}
	}
	return ResumableEvent{}, false
}
