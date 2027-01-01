package keldryon

import (
	"encoding/pem"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
)

func TestExplicitHTTPS(t *testing.T) {
	for _, origin := range []string{"http://localhost", "wss://localhost", "https://", "https://x/", "https://user@x", "https://x?q", "https://x#f", "https://x:0", "https://x:65536", "https://x:0443", "https://-x", "https://x..y", "https://127.1", "https://0x7f000001", "https://0177.0.0.1", "https://[::1]"} {
		_, err := NewHTTPS(origin, nil)
		requireCode(t, err, 0, "invalid_origin")
	}
	_, err := NewHTTPS("https://localhost", []byte("invalid"))
	requireCode(t, err, 0, "invalid_ca")
	dest, err := NewHTTPS("https://example.invalid:443", nil)
	if err != nil || strings.Contains(fmt.Sprintf("%#v", dest), "example.invalid") {
		t.Fatal("expected redacted origin")
	}
	_, err = RoutedMoveHTTPS(t.Context(), map[string]*HTTPS{"entry": dest, "other": loopback(1)}, "entry", token, MatchMoveInput{})
	requireCode(t, err, 0, "invalid_origin")
	_, err = OpenArenaHTTPS(t.Context(), 1, ArenaTicketOutput{Server: "other"}, map[string]*HTTPS{"entry": dest})
	requireCode(t, err, 0, "unknown_server")
}

func secureFixture(t *testing.T, handler http.HandlerFunc) *HTTPS {
	t.Helper()
	server := httptest.NewTLSServer(handler)
	t.Cleanup(server.Close)
	cert := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: server.Certificate().Raw})
	dest, err := NewHTTPS(server.URL, cert)
	if err != nil {
		t.Fatal(err)
	}
	return dest
}

func TestHTTPSRefusesRedirects(t *testing.T) {
	var calls atomic.Int32
	dest := secureFixture(t, func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		if r.URL.Path == "/follow" {
			t.Error("followed redirect")
		}
		http.Redirect(w, r, "/follow", 307)
	})
	player, err := dest.NewPlayer(token)
	if err != nil {
		t.Fatal(err)
	}
	_, err = player.AuthMe(t.Context(), AuthMeInput{})
	requireCode(t, err, 0, "transport")
	_, err = dest.OpenActiveArena(t.Context(), token, 1)
	requireCode(t, err, 0, "transport")
	if calls.Load() != 2 {
		t.Fatal("unexpected request count")
	}
}

func TestHTTPSReadOnlyRecovery(t *testing.T) {
	var moves, reads atomic.Int32
	dest := secureFixture(t, func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/rpc/match.route":
			fmt.Fprint(w, `{"node":"a","owner":null,"epoch":1,"expires_at":null}`)
		case "/v1/rpc/match.move":
			moves.Add(1)
			panic(http.ErrAbortHandler)
		case "/v1/rpc/match.get":
			reads.Add(1)
			fmt.Fprint(w, `{"match_id":1,"version":0,"first_id":1,"second_id":2,"expires_at":null,"first_ready":true,"second_ready":true,"last_take":0,"remaining":15,"state":"playing","turn_id":1,"turn_seconds":30,"winner_id":null}`)
		default:
			t.Error("unexpected request")
		}
	})
	_, err := RoutedMoveHTTPS(t.Context(), map[string]*HTTPS{"a": dest}, "a", token, MatchMoveInput{MatchID: 1, Take: 1})
	requireCode(t, err, 0, "outcome_unknown")
	if moves.Load() != 1 || reads.Load() != 1 {
		t.Fatal("expected exactly one move and one recovery read")
	}
}
