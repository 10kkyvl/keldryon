package keldryon

import (
	"context"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

var (
	token = strings.Repeat("a", 64)
	key   = strings.Repeat("B", 32)
	arena = "arena_" + strings.Repeat("c", 64)
)

func listen(t *testing.T, handler http.HandlerFunc) int {
	t.Helper()
	server := httptest.NewServer(handler)
	t.Cleanup(server.Close)
	return server.Listener.Addr().(*net.TCPAddr).Port
}

func requireCode(t *testing.T, err error, status int, code string) {
	t.Helper()
	var e *Error
	if !errors.As(err, &e) || e.Status != status || e.Code != code {
		t.Fatalf("expected %d %s, got %v", status, code, err)
	}
}

func TestScopes(t *testing.T) {
	var calls atomic.Int32
	port := listen(t, func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		if r.Method != "POST" || r.Header.Get("Content-Type") != "application/json" || r.Header.Get("Cookie") != "" {
			t.Error("wrong method or headers")
		}
		var want, reply string
		switch r.RequestURI {
		case "/v1/rpc/auth.login":
			reply = `{"name":"test","id":1,"token":"` + token + `"}`
		case "/v1/rpc/auth.me":
			want, reply = "Bearer "+token, `{"id":1,"name":"test"}`
		case "/v1/rpc/admin.players":
			want, reply = "Bearer "+key, `{"players":[],"next":null}`
		case "/v1/rpc/server.started":
			want, reply = "Bearer "+arena, `{"started":true}`
		default:
			t.Error("unexpected operation")
		}
		if r.Header.Get("Authorization") != want {
			t.Error("wrong credential")
		}
		io.WriteString(w, reply)
	})
	public, err := NewPublic(port)
	if err != nil {
		t.Fatal(err)
	}
	session, err := public.AuthLogin(t.Context(), AuthLoginInput{Name: "test", Secret: token})
	if err != nil {
		t.Fatal(err)
	}
	player, err := NewPlayer(port, session.Token)
	if err != nil {
		t.Fatal(err)
	}
	me, err := player.AuthMe(t.Context(), AuthMeInput{})
	if err != nil || me.ID != session.ID {
		t.Fatal("player identity", err)
	}
	admin, err := NewAdmin(port, key)
	if err != nil {
		t.Fatal(err)
	}
	page, err := admin.AdminPlayers(t.Context(), AdminPlayersInput{})
	if err != nil || page.Next != nil || page.Players == nil {
		t.Fatal("admin page", err)
	}
	server, err := NewServer(port, arena)
	if err != nil {
		t.Fatal(err)
	}
	started, err := server.ServerStarted(t.Context(), ServerStartedInput{MatchID: 2})
	if err != nil || !started.Started {
		t.Fatal("server start", err)
	}

	for _, c := range []any{public, player, admin, server} {
		display := fmt.Sprintf("%v %#v %+v", c, c, c)
		for _, private := range []string{token, key, arena, "127.0.0.1"} {
			if strings.Contains(display, private) {
				t.Fatal("client formatting exposed private values")
			}
		}
		for name, owner := range map[string]any{"AuthLogin": public, "AuthMe": player, "AdminPlayers": admin, "ServerStarted": server} {
			if _, ok := reflect.TypeOf(c).MethodByName(name); ok != (owner == c) {
				t.Errorf("incorrect %T method set for %s", c, name)
			}
		}
	}
	_, err = (*PlayerClient)(admin).AuthMe(t.Context(), AuthMeInput{})
	requireCode(t, err, 0, "invalid_operation")
	_, err = new(PlayerClient).AuthMe(t.Context(), AuthMeInput{})
	requireCode(t, err, 0, "invalid_operation")
	if calls.Load() != 4 {
		t.Fatal("unexpected request count")
	}
}

func TestInvalidClient(t *testing.T) {
	for _, port := range []int{-1, 0, 65536} {
		_, err := NewPublic(port)
		requireCode(t, err, 0, "invalid_port")
		_, err = OpenGuest(t.Context(), port)
		requireCode(t, err, 0, "invalid_port")
	}
	_, err := NewPlayer(1, token+"\n")
	requireCode(t, err, 0, "invalid_credentials")
	_, err = NewServer(1, token)
	requireCode(t, err, 0, "invalid_credentials")
	_, err = NewAdmin(1, key+" ")
	requireCode(t, err, 0, "invalid_credentials")
}

func TestRequiredNullableAndOptional(t *testing.T) {
	for _, tc := range []struct {
		in   any
		want string
	}{
		{ObjectListInput{OwnerID: 1}, `{"owner_id":1}`},
		{ObjectListInput{OwnerID: 1, Limit: Ptr[float64](0), After: Ptr("")}, `{"after":"","limit":0,"owner_id":1}`},
		{AdminIdentityProofInput{}, `{"purpose":"","subject":"","target_id":null}`},
		{ObjectBatchInput{Puts: []ObjectBatchInputPuts{}, Deletes: Ptr([]ObjectBatchInputDeletes{})},
			`{"deletes":[],"puts":[],"request_id":""}`},
		{ObjectPutInput{PublicRead: Ptr(false), Data: JSON(`{"p":[null,-9007199254740991,0.25]}`)},
			`{"data":{"p":[null,-9007199254740991,0.25]},"name":"","owner_id":0,"public_read":false,"version":0}`},
	} {
		raw, err := encode(tc.in, maxRequest)
		if err != nil || string(raw) != tc.want {
			t.Errorf("%T changed field presence or values", tc.in)
		}
	}
	if _, ok := decode[ObjectListInput]([]byte(`{"owner_id":1,"limit":null}`)); ok {
		t.Fatal("optional is not nullable")
	}
	for _, in := range []any{
		ObjectBatchInput{}, ProfilePutInput{Data: JSON(`{"x":1,"x":2}`)},
		ObjectBatchInput{Puts: []ObjectBatchInputPuts{}, Deletes: Ptr([]ObjectBatchInputDeletes(nil))},
		ProfilePutInput{Data: JSON(`{"x":[1e400]}`)}, ProfilePutInput{Data: JSON(`[9007199254740992]`)},
		ProfilePutInput{Data: JSON(`invalid`)}, ProfilePutInput{OwnerID: math.NaN()},
		AuthLoginInput{Name: "\xff"}, ChatSendInput{Text: strings.Repeat("a", maxRequest)},
	} {
		_, err := encode(in, maxRequest)
		requireCode(t, err, 0, "invalid_input")
	}
}

func TestResponseContractAndErrors(t *testing.T) {
	for _, body := range []string{
		`{"items":[]}`, `{"items":null,"next":null}`, `{"items":[],"Next":null}`,
		`{"items":[],"next":null,"extra":false}`, `{"items":[],"next":null,"next":"x"}`,
		`{"items":[],"next":null} {}`, `{"items":[null],"next":null}`,
		`{"items":[{"name":"ok","public_read":true,"version":null}],"next":null}`,
		`{"items":[{"name":"ok","public_read":true,"version":1,"extra":0}],"next":null}`,
	} {
		if _, ok := decode[ObjectListOutput]([]byte(body)); ok {
			t.Error("accepted invalid page")
		}
	}
	for _, body := range []string{`[9007199254740992]`, `{"deep":[1e400]}`, `{"a":1,"a":2}`} {
		if _, ok := decode[ProfileGetOutput]([]byte(`{"owner_id":1,"version":1,"data":` + body + `}`)); ok {
			t.Error("accepted ambiguous JSON")
		}
	}
	for _, tc := range []struct {
		status     int
		body, code string
	}{
		{409, `{"error":"conflict"}`, "conflict"},
		{401, `{"error":"unauthorized","body":false}`, "invalid_response"},
		{500, `{"error":"` + token + `"}`, "invalid_response"},
		{200, `{"error":"not_found"}`, "invalid_response"},
		{200, strings.Repeat(" ", maxResponse) + `{"id":1,"name":"test"}`, "invalid_response"},
		{200, token, "invalid_response"},
	} {
		port := listen(t, func(w http.ResponseWriter, r *http.Request) {
			w.WriteHeader(tc.status)
			io.WriteString(w, tc.body)
		})
		player, err := NewPlayer(port, token)
		if err != nil {
			t.Fatal(err)
		}
		_, err = player.AuthMe(t.Context(), AuthMeInput{})
		requireCode(t, err, tc.status, tc.code)
		if strings.Contains(err.Error(), token) {
			t.Fatal("response leaked")
		}
	}
}

func TestWriteRedirectTruncationAndContext(t *testing.T) {
	var calls atomic.Int32
	port := listen(t, func(w http.ResponseWriter, r *http.Request) {
		if r.RequestURI != "/v1/rpc/profile.delete" {
			t.Error("redirect followed")
		}
		switch calls.Add(1) {
		case 1:
			http.Redirect(w, r, "/elsewhere", 307)
		case 2:
			w.Header().Set("Content-Length", "64")
			io.WriteString(w, `{"deleted":`)
		default:
			t.Error("unexpected retry")
		}
	})
	player, err := NewPlayer(port, token)
	if err != nil {
		t.Fatal(err)
	}
	write := func(ctx context.Context) error {
		_, err := player.ProfileDelete(ctx, ProfileDeleteInput{OwnerID: 1, Version: 2})
		return err
	}
	requireCode(t, write(t.Context()), 0, "transport")
	requireCode(t, write(t.Context()), 200, "transport")
	cancelled, cancel := context.WithCancel(t.Context())
	cancel()
	if !errors.Is(write(cancelled), context.Canceled) {
		t.Fatal("lost cancellation")
	}
	expired, stop := context.WithDeadline(t.Context(), time.Unix(1, 0))
	defer stop()
	if !errors.Is(write(expired), context.DeadlineExceeded) {
		t.Fatal("lost deadline")
	}
	if calls.Load() != 2 {
		t.Fatal("unexpected requests")
	}
}
