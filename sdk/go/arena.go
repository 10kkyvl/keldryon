package keldryon

import (
	"context"
	"net/http"
	"strconv"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
)

// Arena is one match with one reader and one writer. Never retry an admission automatically.
type Arena struct {
	socket           *websocket.Conn
	match            float64
	active           bool
	tick             float64
	stopped          atomic.Pointer[Error]
	reading, writing atomic.Bool
}

// ArenaState is a server snapshot. Seat through Held are only present on the API socket.
type ArenaState struct {
	Event     string     `json:"event"`
	MatchID   float64    `json:"match_id"`
	Ticks     float64    `json:"ticks"`
	Positions []float64  `json:"positions"`
	WinnerID  *float64   `json:"winner_id"`
	Terminal  bool       `json:"terminal"`
	Inputs    *[]float64 `json:"inputs,omitempty"`
	Seat      *float64   `json:"seat,omitempty"`
	Ready     *bool      `json:"ready,omitempty"`
	Mode      *string    `json:"mode,omitempty"`
	Epoch     *float64   `json:"epoch,omitempty"`
	Accepted  *[]float64 `json:"accepted,omitempty"`
	Held      *[]bool    `json:"held,omitempty"`
}

// OpenArena spends the calling player's ticket on the configured loopback port.
func OpenArena(ctx context.Context, match float64, ticket ArenaTicketOutput, ports map[string]int) (*Arena, error) {
	port, ok := ports[ticket.Server]
	if !ok {
		return nil, failure(0, "unknown_server")
	}
	if !hex32.MatchString(ticket.Ticket) {
		return nil, failure(0, "invalid_credentials")
	}
	return loopback(port).dialArena(ctx, ticket.Ticket, match, false)
}

// OpenActiveArena opens or resumes directly on a trusted API port.
func OpenActiveArena(ctx context.Context, port int, token string, match float64) (*Arena, error) {
	return loopback(port).OpenActiveArena(ctx, token, match)
}

func (h *HTTPS) OpenActiveArena(ctx context.Context, token string, match float64) (*Arena, error) {
	if !playerToken.MatchString(token) {
		return nil, failure(0, "invalid_credentials")
	}
	return h.dialArena(ctx, token, match, true)
}

func (h *HTTPS) dialArena(ctx context.Context, token string, match float64, active bool) (*Arena, error) {
	if _, err := h.endpoint("arena", "", nil); err != nil {
		return nil, err
	}
	if !positiveInteger(match) {
		return nil, failure(0, "invalid_input")
	}
	headers := http.Header{"Authorization": {"Bearer " + token}}
	if active {
		headers.Set("X-Keldryon-Match", strconv.FormatInt(int64(match), 10))
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	socket, resp, err := websocket.Dial(ctx, h.origin+"/arena", &websocket.DialOptions{HTTPClient: h.client, HTTPHeader: headers})
	if err != nil {
		if resp != nil {
			if resp.StatusCode == 401 && !active {
				return nil, failure(401, "invalid_ticket")
			}
			codes := map[int]string{400: "invalid_input", 401: "unauthorized", 404: "not_found", 409: "conflict", 410: "expired", 429: "rate_limited", 503: "unavailable"}
			if code := codes[resp.StatusCode]; code != "" {
				return nil, failure(resp.StatusCode, code)
			}
		}
		return nil, transport(ctx, 0)
	}
	socket.SetReadLimit(8192)
	return &Arena{socket: socket, match: match, active: active, tick: -1}, nil
}

func (a *Arena) stop(err *Error) error {
	if a.stopped.CompareAndSwap(nil, err) && a.socket != nil {
		_ = a.socket.CloseNow()
	}
	e := a.stopped.Load()
	return failure(e.Status, e.Code)
}

// Close cancels any pending operations. Repeated calls are safe.
func (a *Arena) Close() { a.stop(failure(0, "cancelled")) }

func (a *Arena) check() error {
	if e := a.stopped.Load(); e != nil {
		return failure(e.Status, e.Code)
	}
	if a.socket == nil {
		return failure(0, "closed")
	}
	return nil
}

// Send changes the runner's input on the standalone worker.
func (a *Arena) Send(ctx context.Context, run bool) error { return a.send(ctx, run, nil) }

// SendAt submits a numbered input on the resumable API socket.
func (a *Arena) SendAt(ctx context.Context, run bool, seq float64) error {
	return a.send(ctx, run, &seq)
}

func (a *Arena) send(ctx context.Context, run bool, seq *float64) error {
	if !a.writing.CompareAndSwap(false, true) {
		return failure(0, "busy")
	}
	defer a.writing.Store(false)
	if err := a.check(); err != nil {
		return err
	}
	if a.active != (seq != nil) || seq != nil && (!positiveInteger(*seq) || *seq > 512) {
		return failure(0, "invalid_input")
	}
	raw, err := encode(struct {
		Run bool     `json:"run"`
		Seq *float64 `json:"seq,omitempty"`
	}{run, seq}, 128)
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	if a.socket.Write(ctx, websocket.MessageText, raw) != nil {
		return a.stop(transport(ctx, 0))
	}
	return nil
}

// Next returns one checked snapshot. A terminal snapshot releases the socket.
func (a *Arena) Next(ctx context.Context) (ArenaState, error) {
	if !a.reading.CompareAndSwap(false, true) {
		return ArenaState{}, failure(0, "busy")
	}
	defer a.reading.Store(false)
	if err := a.check(); err != nil {
		return ArenaState{}, err
	}
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	kind, raw, err := a.socket.Read(ctx)
	if err != nil {
		return ArenaState{}, a.stop(transport(ctx, 0))
	}
	s, ok := decode[ArenaState](raw)
	if kind != websocket.MessageText || !ok || !a.valid(s) {
		return ArenaState{}, a.stop(failure(0, "invalid_response"))
	}
	a.tick = s.Ticks
	if s.Terminal {
		a.stop(failure(0, "closed"))
	}
	return s, nil
}

func index(n, max float64) bool { return n == 0 || positiveInteger(n) && n <= max }

func (a *Arena) valid(s ArenaState) bool {
	if s.Event != "state" || s.MatchID != a.match || !index(s.Ticks, 240) || len(s.Positions) != 2 {
		return false
	}
	x, y := s.Positions[0], s.Positions[1]
	reached := x == 10 || y == 10
	limit := a.active && s.Mode != nil && *s.Mode == "fixed" && s.Ticks == 240
	if !index(x, min(10, s.Ticks)) || !index(y, min(10, s.Ticks)) || s.Terminal != (reached || limit) ||
		(s.WinnerID != nil) != (reached && x != y) || s.WinnerID != nil && !positiveInteger(*s.WinnerID) {
		return false
	}
	if (a.active || s.Terminal) != (s.Inputs != nil) {
		return false
	}
	if s.Inputs != nil {
		if len(*s.Inputs) != int(s.Ticks) {
			return false
		}
		for _, mask := range *s.Inputs {
			if !index(mask, 3) {
				return false
			}
			x -= float64(int(mask) & 1)
			y -= float64(int(mask) >> 1)
		}
		if x != 0 || y != 0 {
			return false
		}
	}
	if !a.active {
		return s.Ticks == a.tick+1 && s.Seat == nil && s.Ready == nil && s.Mode == nil && s.Epoch == nil && s.Accepted == nil && s.Held == nil
	}
	return s.Ticks >= a.tick && s.Seat != nil && index(*s.Seat, 1) && s.Ready != nil && s.Mode != nil &&
		(*s.Mode == "turn" || *s.Mode == "fixed") && s.Epoch != nil && positiveInteger(*s.Epoch) &&
		s.Held != nil && len(*s.Held) == 2 && s.Accepted != nil && len(*s.Accepted) == 2 &&
		index((*s.Accepted)[0], 512) && index((*s.Accepted)[1], 512)
}
