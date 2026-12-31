package keldryon

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"regexp"
)

// NewRequestID returns a fresh ID for one logical batch or reservation.
// Persist the entire input, including this ID, before the first submission.
func NewRequestID() string {
	var b [16]byte
	rand.Read(b[:])
	return hex.EncodeToString(b[:])
}

// Batch holds the exact request bytes for an explicit replay.
type Batch struct {
	body []byte
	id   string
	puts int
}

func (Batch) String() string     { return "keldryon batch" }
func (b Batch) GoString() string { return b.String() }

// PrepareBatch takes a snapshot independent of caller-owned JSON and slices.
func PrepareBatch(input ObjectBatchInput) (Batch, error) {
	if !hex32.MatchString(input.RequestID) {
		return Batch{}, failure(0, "invalid_input")
	}
	body, err := encode(input, maxRequest)
	if err != nil {
		return Batch{}, err
	}
	return Batch{body, input.RequestID, len(input.Puts)}, nil
}

// Submit makes one attempt. Retry with the same batch and owner only.
func (b Batch) Submit(ctx context.Context, player *PlayerClient) (ObjectBatchOutput, error) {
	receipt, err := submit[ObjectBatchOutput](ctx, player.endpoint, "player", "object.batch", b.body)
	if err == nil && (receipt.RequestID != b.id || len(receipt.Versions) != b.puts) {
		return ObjectBatchOutput{}, failure(200, "invalid_response")
	}
	for _, version := range receipt.Versions {
		if !positiveInteger(version) {
			return ObjectBatchOutput{}, failure(200, "invalid_response")
		}
	}
	return receipt, err
}

// Reservation fixes the ID, period, expected price and allocation for replay.
type Reservation struct {
	body         []byte
	id, period   string
	price, slots float64
}

func (Reservation) String() string     { return "keldryon reservation" }
func (r Reservation) GoString() string { return r.String() }

var reservationID = regexp.MustCompile("^[A-Za-z0-9_-]{1,64}$")

// PrepareReservation takes a snapshot of a previously quoted reservation.
func PrepareReservation(input AdminReserveInput) (Reservation, error) {
	units := input.Allocation.Units
	if !reservationID.MatchString(input.RequestID) || !positiveInteger(units) || units > 100 {
		return Reservation{}, failure(0, "invalid_input")
	}
	// A standby affects the price only, never the playable capacity.
	slots := units
	switch input.Allocation.Plan {
	case "shared":
	case "dedicated":
		slots *= 4
	default:
		return Reservation{}, failure(0, "invalid_input")
	}
	body, err := encode(input, maxRequest)
	if err != nil {
		return Reservation{}, err
	}
	return Reservation{body, input.RequestID, input.Period, input.ExpectedCents, slots}, nil
}

// Submit makes one attempt. A new ID would book another block of capacity.
func (r Reservation) Submit(ctx context.Context, admin *AdminClient) (AdminReserveOutput, error) {
	receipt, err := submit[AdminReserveOutput](ctx, admin.endpoint, "admin", "admin.reserve", r.body)
	if err == nil && (!positiveInteger(receipt.ID) || receipt.RequestID != r.id ||
		receipt.Period != r.period || receipt.AmountCents != r.price || receipt.SlotsAdded != r.slots) {
		return AdminReserveOutput{}, failure(200, "invalid_response")
	}
	return receipt, err
}
