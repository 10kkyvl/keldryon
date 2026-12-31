package keldryon

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"sync/atomic"
	"testing"
)

var (
	oldSecret  = strings.Repeat("d", 64)
	proposed   = strings.Repeat("e", 64)
	freshToken = strings.Repeat("f", 64)
)

func account() Credentials {
	return Credentials{AuthRegisterOutput: AuthRegisterOutput{ID: 7, Name: "sample", Secret: oldSecret, Token: token}}
}

func TestRotateRequiresStorageBeforeConfirm(t *testing.T) {
	var calls atomic.Int32
	port := listen(t, func(w http.ResponseWriter, r *http.Request) {
		if calls.Add(1) != 1 || r.RequestURI != "/v1/rpc/auth.rotate_begin" || r.Header.Get("Authorization") != "Bearer "+token {
			t.Error("unexpected operation or credential")
		}
		fmt.Fprintf(w, `{"id":7,"name":"sample","secret":"%s","expires_at":500}`, proposed)
	})
	_, _, err := RotateSecret(t.Context(), port, account(), func(pending Credentials) error {
		if pending.Next != proposed || pending.ExpiresAt != 500 || pending.AuthRegisterOutput != account().AuthRegisterOutput {
			t.Fatal("incomplete proposal")
		}
		return errors.New(proposed)
	})
	requireCode(t, err, 0, "storage")
	if strings.Contains(err.Error(), proposed) || calls.Load() != 1 {
		t.Fatal("unsafe storage failure")
	}
}

func TestResumeRotation(t *testing.T) {
	for _, tc := range []struct {
		label   string
		status  int
		calls   int32
		code    string
		changed bool
	}{
		{"confirm", 200, 1, "", true},
		{"previously committed", 401, 2, "", true},
		{"expired proposal", 401, 3, "", false},
		{"transport loss", 200, 1, "transport", false},
		{"different account", 200, 1, "invalid_response", false},
		{"not authorized envelope", 401, 1, "invalid_response", false},
		{"service failure", 503, 1, "unavailable", false},
	} {
		t.Run(tc.label, func(t *testing.T) {
			var calls atomic.Int32
			port := listen(t, func(w http.ResponseWriter, r *http.Request) {
				n := calls.Add(1)
				var body map[string]string
				if json.NewDecoder(r.Body).Decode(&body) != nil {
					t.Error("bad request")
					return
				}
				switch n {
				case 1:
					if r.RequestURI != "/v1/rpc/auth.rotate_confirm" || r.Header.Get("Authorization") != "Bearer "+token ||
						len(body) != 1 || body["secret"] != proposed {
						t.Error("unexpected confirmation")
					}
				case 2, 3:
					if r.RequestURI != "/v1/rpc/auth.login" || r.Header.Get("Authorization") != "" || body["name"] != "sample" ||
						(n == 2 && body["secret"] != proposed) || (n == 3 && body["secret"] != oldSecret) {
						t.Error("unexpected recovery login")
					}
				default:
					t.Error("unexpected request")
				}
				if tc.label == "transport loss" {
					w.Header().Set("Content-Length", "80")
					io.WriteString(w, `{"id":`)
					return
				}
				if n == 1 && tc.status != 200 {
					w.WriteHeader(tc.status)
					if tc.status == 503 {
						io.WriteString(w, `{"error":"unavailable"}`)
						return
					}
					if tc.label == "not authorized envelope" {
						io.WriteString(w, `{"error":"unknown"}`)
						return
					}
					io.WriteString(w, `{"error":"unauthorized"}`)
					return
				}
				if n == 2 && tc.calls == 3 {
					w.WriteHeader(401)
					io.WriteString(w, `{"error":"unauthorized"}`)
					return
				}
				id := 7
				if tc.label == "different account" {
					id = 8
				}
				fmt.Fprintf(w, `{"id":%d,"name":"sample","token":"%s"}`, id, freshToken)
			})
			pending := account()
			pending.Next = proposed
			pending.ExpiresAt = 500
			saved := pending
			got, changed, err := ResumeRotation(t.Context(), port, pending, func(c Credentials) error { saved = c; return nil })
			if calls.Load() != tc.calls {
				t.Fatal("unexpected attempts")
			}
			if tc.code != "" {
				requireCode(t, err, tc.status, tc.code)
				if saved != pending {
					t.Fatal("lost pending proposal")
				}
				return
			}
			expected := account()
			expected.Token = freshToken
			if tc.changed {
				expected.Secret = proposed
			}
			if err != nil || changed != tc.changed || got != expected || saved != got {
				t.Fatal("wrong recovered record", err)
			}
		})
	}
}

func TestBatchExplicitReplay(t *testing.T) {
	input := ObjectBatchInput{RequestID: NewRequestID(), Puts: []ObjectBatchInputPuts{
		{Name: "save", OwnerID: 7, Data: JSON(`{"level":1}`), PublicRead: Ptr(false)},
	}}
	original, err := json.Marshal(input)
	if err != nil {
		t.Fatal(err)
	}
	batch, err := PrepareBatch(input)
	if err != nil {
		t.Fatal(err)
	}
	// Caller edits cannot change the pending write, even through references.
	input.Puts[0].Name = "other"
	input.Puts[0].Data[9] = '2'
	*input.Puts[0].PublicRead = true
	var calls atomic.Int32
	port := listen(t, func(w http.ResponseWriter, r *http.Request) {
		body, err := io.ReadAll(r.Body)
		if err != nil || !bytes.Equal(body, original) || r.RequestURI != "/v1/rpc/object.batch" {
			t.Error("batch changed")
		}
		switch calls.Add(1) {
		case 1:
			w.Header().Set("Content-Length", "90")
			io.WriteString(w, `{"request_id":`)
		case 2:
			fmt.Fprintf(w, `{"request_id":"%s","versions":[12]}`, input.RequestID)
		case 3:
			io.WriteString(w, `{"request_id":"other","versions":[12]}`)
		case 4:
			fmt.Fprintf(w, `{"request_id":"%s","versions":[0]}`, input.RequestID)
		case 5:
			fmt.Fprintf(w, `{"request_id":"%s","versions":[1.5]}`, input.RequestID)
		default:
			t.Error("unexpected submission")
		}
	})
	player, err := NewPlayer(port, token)
	if err != nil {
		t.Fatal(err)
	}
	_, err = batch.Submit(t.Context(), player)
	requireCode(t, err, 200, "transport")
	if calls.Load() != 1 {
		t.Fatal("implicit retry")
	}
	receipt, err := batch.Submit(t.Context(), player)
	if err != nil || len(receipt.Versions) != 1 || receipt.Versions[0] != 12 {
		t.Fatal("missing receipt", err)
	}
	for range 3 {
		_, err = batch.Submit(t.Context(), player)
		requireCode(t, err, 200, "invalid_response")
	}
}

func TestReservationChecksReceipt(t *testing.T) {
	for _, tc := range []struct {
		name, plan                      string
		units, price, amount, slots, id float64
		accept                          bool
	}{
		{"shared", "shared", 1, 550, 550, 1, 3, true},
		{"extra slot", "shared", 1, 550, 550, 2, 3, false},
		{"dedicated", "dedicated", 2, 18000, 18000, 8, 4, true},
		{"missing slots", "dedicated", 2, 18000, 18000, 4, 4, false},
		{"wrong price", "shared", 1, 550, 551, 1, 3, false},
		{"zero id", "shared", 1, 550, 550, 1, 0, false},
		{"fractional id", "shared", 1, 550, 550, 1, 1.5, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			input := AdminReserveInput{
				RequestID: NewRequestID(), Period: "2030-01", Revision: 1, ExpectedCents: tc.price,
				Allocation: AdminReserveInputAllocation{Plan: tc.plan, Units: tc.units},
			}
			reservation, err := PrepareReservation(input)
			if err != nil {
				t.Fatal(err)
			}
			port := listen(t, func(w http.ResponseWriter, r *http.Request) {
				var got AdminReserveInput
				if r.RequestURI != "/v1/rpc/admin.reserve" || r.Header.Get("Authorization") != "Bearer "+key ||
					json.NewDecoder(r.Body).Decode(&got) != nil || got != input {
					t.Error("reservation changed")
				}
				fmt.Fprintf(w, `{"id":%g,"period":"2030-01","request_id":"%s","slots_added":%g,"amount_cents":%g}`, tc.id, input.RequestID, tc.slots, tc.amount)
			})
			admin, err := NewAdmin(port, key)
			if err != nil {
				t.Fatal(err)
			}
			receipt, err := reservation.Submit(t.Context(), admin)
			if !tc.accept {
				requireCode(t, err, 200, "invalid_response")
			} else if err != nil || receipt.ID != tc.id || receipt.SlotsAdded != tc.slots {
				t.Fatal("invalid reservation", err)
			}
		})
	}
}
