// Package keldryon provides role-specific clients for v1 RPCs and
// independent guest WebSocket connections. Use trusted HTTPS origins or loopback ports.
// Each RPC method makes at most one request. A failed write may have committed.
package keldryon

import (
	"bytes"
	"context"
	"crypto/tls"
	"fmt"
	"io"
	"net"
	"net/http"
	"regexp"
	"strconv"
	"time"
)

// Error reports a known code without server text or transport details.
// Status is zero if no HTTP response was received.
type Error struct {
	Status int
	Code   string
}

func (e *Error) Error() string {
	return fmt.Sprintf("keldryon: %s (%d)", e.Code, e.Status)
}

func (e *Error) Unwrap() error {
	switch e.Code {
	case "timeout":
		return context.DeadlineExceeded
	case "cancelled":
		return context.Canceled
	}
	return nil
}

func failure(status int, code string) *Error {
	return &Error{Status: status, Code: code}
}

func transport(ctx context.Context, status int) *Error {
	switch ctx.Err() {
	case context.Canceled:
		return failure(status, "cancelled")
	case context.DeadlineExceeded:
		return failure(status, "timeout")
	}
	return failure(status, "transport")
}

const timeout = 6 * time.Second

// One HTTP exchange per connection. Never inherit proxies or cookies, follow
// redirects, decompress replies or reuse connections for implicit retries.
func oneShot(config *tls.Config) *http.Client {
	return &http.Client{
		Transport: &http.Transport{
			TLSClientConfig:        config,
			DialContext:            (&net.Dialer{Timeout: timeout}).DialContext,
			DisableKeepAlives:      true,
			DisableCompression:     true,
			MaxResponseHeaderBytes: 16 << 10,
		},
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
}

var localClient = oneShot(nil)

func loopback(port int) *HTTPS {
	if port < 1 || port > 65535 {
		return nil
	}
	return &HTTPS{"http://127.0.0.1:" + strconv.Itoa(port), localClient}
}

type endpoint struct {
	dest        HTTPS
	role, token string
}

func (e endpoint) String() string   { return "keldryon " + e.role + " client" }
func (e endpoint) GoString() string { return e.String() }

type PublicClient struct{ endpoint }
type PlayerClient struct{ endpoint }
type AdminClient struct{ endpoint }
type ServerClient struct{ endpoint }

var (
	playerToken = regexp.MustCompile("^[a-f0-9]{64}$")
	adminKey    = regexp.MustCompile("^[A-Za-z0-9_-]{32,128}$")
	serverToken = regexp.MustCompile("^arena_[a-f0-9]{64}$")
)

func (h *HTTPS) endpoint(role, token string, format *regexp.Regexp) (endpoint, error) {
	if h == nil {
		return endpoint{}, failure(0, "invalid_port")
	}
	if h.client == nil {
		return endpoint{}, failure(0, "invalid_origin")
	}
	if format != nil && !format.MatchString(token) {
		return endpoint{}, failure(0, "invalid_credentials")
	}
	return endpoint{*h, role, token}, nil
}

// NewPublic creates an anonymous registration and login client.
func NewPublic(port int) (*PublicClient, error) {
	return loopback(port).NewPublic()
}

func (h *HTTPS) NewPublic() (*PublicClient, error) {
	e, err := h.endpoint("public", "", nil)
	if err != nil {
		return nil, err
	}
	return &PublicClient{e}, nil
}

// NewPlayer binds one session. Create another client after login or rotation.
func NewPlayer(port int, token string) (*PlayerClient, error) {
	return loopback(port).NewPlayer(token)
}

func (h *HTTPS) NewPlayer(token string) (*PlayerClient, error) {
	e, err := h.endpoint("player", token, playerToken)
	if err != nil {
		return nil, err
	}
	return &PlayerClient{e}, nil
}

// NewAdmin binds an operator key. Keep this client out of player builds.
func NewAdmin(port int, key string) (*AdminClient, error) {
	e, err := loopback(port).endpoint("admin", key, adminKey)
	if err != nil {
		return nil, err
	}
	return &AdminClient{e}, nil
}

// NewServer binds the dispatcher token for one allocation.
func NewServer(port int, token string) (*ServerClient, error) {
	e, err := loopback(port).endpoint("server", token, serverToken)
	if err != nil {
		return nil, err
	}
	return &ServerClient{e}, nil
}

func call[T any](ctx context.Context, e endpoint, role, operation string, input any) (T, error) {
	raw, err := encode(input, maxRequest)
	if err != nil {
		var zero T
		return zero, err
	}
	return submit[T](ctx, e, role, operation, raw)
}

func submit[T any](ctx context.Context, e endpoint, role, operation string, raw []byte) (T, error) {
	var zero T
	// Even an explicit conversion between client types must not send a key
	// under a different role. The zero value has no role.
	if e.role != role {
		return zero, failure(0, "invalid_operation")
	}
	if len(raw) == 0 {
		return zero, failure(0, "invalid_input")
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	status, body, err := e.post(ctx, "rpc/"+operation, raw, maxResponse)
	if err != nil {
		return zero, err
	}
	if status == http.StatusOK {
		if out, ok := decode[T](body); ok {
			return out, nil
		}
	} else if status >= 400 {
		server, ok := decode[struct {
			Code string `json:"error"`
		}](body)
		if ok && knownCode(server.Code) {
			return zero, failure(status, server.Code)
		}
	}
	return zero, failure(status, "invalid_response")
}

func (e endpoint) post(ctx context.Context, path string, raw []byte, limit int64) (int, []byte, error) {
	req, err := http.NewRequestWithContext(ctx, "POST", e.dest.origin+"/v1/"+path, bytes.NewReader(raw))
	if err != nil {
		return 0, nil, transport(ctx, 0)
	}
	if raw != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if e.token != "" {
		req.Header.Set("Authorization", "Bearer "+e.token)
	}
	resp, err := e.dest.client.Do(req)
	if err != nil {
		return 0, nil, transport(ctx, 0)
	}
	defer resp.Body.Close()
	status := resp.StatusCode
	if status < 200 {
		return status, nil, failure(status, "invalid_response")
	}
	if status >= 300 && status < 400 {
		return 0, nil, failure(0, "transport")
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil {
		return status, nil, transport(ctx, status)
	}
	if int64(len(body)) > limit {
		return status, nil, failure(status, "invalid_response")
	}
	return status, body, nil
}

func knownCode(code string) bool {
	switch code {
	case "invalid_input", "unauthorized", "forbidden", "admin_disabled", "not_found", "ticket_expired",
		"conflict", "object_limit", "too_large", "json_required", "rate_limited",
		"not_owner", "region_unavailable", "capacity_full", "budget_exceeded",
		"queue_full", "database_disabled", "unavailable":
		return true
	}
	return false
}
