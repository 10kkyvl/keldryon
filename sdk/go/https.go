package keldryon

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"net"
	"net/http"
	"regexp"
	"strconv"
	"strings"
)

// HTTPS binds RPCs, WebSocket upgrades and reconnects to the same trusted origin.
type HTTPS struct {
	origin string
	client *http.Client
}

func (HTTPS) String() string     { return "keldryon destination" }
func (h HTTPS) GoString() string { return h.String() }

var numericLabel = regexp.MustCompile("^(?:[0-9]+|0[xX][0-9a-fA-F]*)$")
var label = regexp.MustCompile("^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$")

func validOrigin(origin string) bool {
	authority, ok := strings.CutPrefix(origin, "https://")
	if !ok {
		return false
	}
	host, port, explicit := strings.Cut(authority, ":")
	if explicit {
		n, err := strconv.Atoi(port)
		if err != nil || n < 1 || n > 65535 || strconv.Itoa(n) != port {
			return false
		}
	}
	if len(host) > 253 {
		return false
	}
	if strings.Trim(host, "0123456789.") == "" {
		return net.ParseIP(host) != nil
	}
	if numericLabel.MatchString(host[strings.LastIndexByte(host, '.')+1:]) {
		return false
	}
	for part := range strings.SplitSeq(host, ".") {
		if !label.MatchString(part) {
			return false
		}
	}
	return true
}

// NewHTTPS accepts https://host[:port] only. A non-nil CA bundle replaces the system roots.
func NewHTTPS(origin string, caPEM []byte) (*HTTPS, error) {
	if !validOrigin(origin) {
		return nil, failure(0, "invalid_origin")
	}
	config := &tls.Config{MinVersion: tls.VersionTLS12}
	if caPEM != nil {
		config.RootCAs = x509.NewCertPool()
		if !config.RootCAs.AppendCertsFromPEM(caPEM) {
			return nil, failure(0, "invalid_ca")
		}
	}
	return &HTTPS{origin, oneShot(config)}, nil
}

func trusted(nodes map[string]*HTTPS) error {
	if len(nodes) == 0 || len(nodes) > 128 {
		return failure(0, "invalid_input")
	}
	for id, h := range nodes {
		if id == "" || h == nil || h.client == nil || !strings.HasPrefix(h.origin, "https://") {
			return failure(0, "invalid_origin")
		}
	}
	return nil
}

// OpenArenaHTTPS resolves a ticket's logical server name within the caller's trusted map.
func OpenArenaHTTPS(ctx context.Context, match float64, ticket ArenaTicketOutput, nodes map[string]*HTTPS) (*Arena, error) {
	if err := trusted(nodes); err != nil {
		return nil, err
	}
	h := nodes[ticket.Server]
	if h == nil {
		return nil, failure(0, "unknown_server")
	}
	if !hex32.MatchString(ticket.Ticket) {
		return nil, failure(0, "invalid_credentials")
	}
	return h.dialArena(ctx, ticket.Ticket, match, false)
}

// RoutedMove reports either a direct reply or a fresh snapshot. A snapshot
// never proves which caller advanced the version.
type RoutedMove struct {
	Snapshot MatchGetOutput
	Source   string
}

// RoutedMoveHTTPS follows match.route for up to six hops and sends at most one move.
// After a lost reply only read committed state, using the original entry.
func RoutedMoveHTTPS(ctx context.Context, nodes map[string]*HTTPS, entry, token string, move MatchMoveInput) (RoutedMove, error) {
	if err := trusted(nodes); err != nil {
		return RoutedMove{}, err
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	node := entry
	seen := map[string]bool{}
	for range 6 {
		h := nodes[node]
		if h == nil {
			return RoutedMove{}, failure(0, "unknown_node")
		}
		if seen[node] {
			return RoutedMove{}, failure(0, "route_loop")
		}
		seen[node] = true
		player, err := h.NewPlayer(token)
		if err != nil {
			return RoutedMove{}, err
		}
		route, err := player.MatchRoute(ctx, MatchRouteInput{MatchID: move.MatchID})
		if err != nil {
			return RoutedMove{}, err
		}
		if route.Node != node {
			return RoutedMove{}, failure(0, "unknown_node")
		}
		if route.Owner != nil && *route.Owner != node {
			node = *route.Owner
			continue
		}
		reply, err := player.MatchMove(ctx, move)
		if err == nil {
			if reply.MatchID != move.MatchID || reply.Version != move.Version+1 {
				return RoutedMove{}, failure(0, "invalid_response")
			}
			return RoutedMove{MatchGetOutput(reply), "reply"}, nil
		}
		e, ok := err.(*Error)
		if !ok || e.Code != "transport" && e.Code != "timeout" && e.Code != "unavailable" {
			return RoutedMove{}, err
		}
		reader, err := nodes[entry].NewPlayer(token)
		if err != nil {
			return RoutedMove{}, err
		}
		snapshot, err := reader.MatchGet(ctx, MatchGetInput{MatchID: move.MatchID})
		if err != nil {
			return RoutedMove{}, err
		}
		if snapshot.MatchID != move.MatchID || snapshot.Version < move.Version {
			return RoutedMove{}, failure(0, "invalid_response")
		}
		if snapshot.Version == move.Version && snapshot.State == "playing" {
			return RoutedMove{}, failure(0, "outcome_unknown")
		}
		return RoutedMove{snapshot, "snapshot"}, nil
	}
	return RoutedMove{}, failure(0, "route_limit")
}
