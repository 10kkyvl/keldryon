package keldryon

import (
	"context"
	"errors"
	"math"
)

// Credentials holds the entire private record for recoverable rotation.
// A nonempty Next means confirmation is pending. Keep both secrets until
// the final record has been saved, even after the proposal deadline.
type Credentials struct {
	AuthRegisterOutput
	Next      string  `json:"next,omitempty"`
	ExpiresAt float64 `json:"expires_at,omitempty"`
}

func (Credentials) String() string     { return "keldryon credentials" }
func (c Credentials) GoString() string { return c.String() }

// SaveCredentials must atomically replace the previous record in protected
// storage and return nil only after a durable write. Serialize per account.
type SaveCredentials func(Credentials) error

func (c Credentials) valid() bool {
	return positiveInteger(c.ID) && c.Name != "" && playerToken.MatchString(c.Secret)
}

// RotateSecret saves the proposal before confirmation. The bool is true only
// if the proposed secret was activated. On failure reload the last durable
// record. If Next is set, call ResumeRotation instead of beginning again.
func RotateSecret(ctx context.Context, port int, current Credentials, save SaveCredentials) (Credentials, bool, error) {
	return loopback(port).RotateSecret(ctx, current, save)
}

func (h *HTTPS) RotateSecret(ctx context.Context, current Credentials, save SaveCredentials) (Credentials, bool, error) {
	if !current.valid() || current.Next != "" || save == nil {
		return Credentials{}, false, failure(0, "invalid_input")
	}
	player, err := h.NewPlayer(current.Token)
	if err != nil {
		return Credentials{}, false, err
	}
	proposal, err := player.AuthRotateBegin(ctx, AuthRotateBeginInput{Secret: current.Secret})
	if err != nil {
		return Credentials{}, false, err
	}
	if proposal.ID != current.ID || proposal.Name != current.Name ||
		!playerToken.MatchString(proposal.Secret) || proposal.Secret == current.Secret ||
		proposal.ExpiresAt <= 0 || math.Trunc(proposal.ExpiresAt) != proposal.ExpiresAt {
		return Credentials{}, false, failure(200, "invalid_response")
	}
	current.Next = proposal.Secret
	current.ExpiresAt = proposal.ExpiresAt
	if save(current) != nil {
		return Credentials{}, false, failure(0, "storage")
	}
	return h.ResumeRotation(ctx, current, save)
}

func unauthorized(err error) bool {
	var e *Error
	return errors.As(err, &e) && e.Status == 401 && e.Code == "unauthorized"
}

// ResumeRotation confirms only the saved proposal. After a definitive denial
// it tries login with the proposed secret, then the old one. A transport error
// stops recovery because a successful confirmation or login may have committed.
func ResumeRotation(ctx context.Context, port int, pending Credentials, save SaveCredentials) (Credentials, bool, error) {
	return loopback(port).ResumeRotation(ctx, pending, save)
}

func (h *HTTPS) ResumeRotation(ctx context.Context, pending Credentials, save SaveCredentials) (Credentials, bool, error) {
	if !pending.valid() || !playerToken.MatchString(pending.Next) ||
		pending.Next == pending.Secret || save == nil {
		return Credentials{}, false, failure(0, "invalid_input")
	}
	player, err := h.NewPlayer(pending.Token)
	if err != nil {
		return Credentials{}, false, err
	}
	reply, err := player.AuthRotateConfirm(ctx, AuthRotateConfirmInput{Secret: pending.Next})
	session := AuthLoginOutput(reply)
	secret := pending.Next
	if unauthorized(err) {
		public, openErr := h.NewPublic()
		if openErr != nil {
			return Credentials{}, false, openErr
		}
		session, err = public.AuthLogin(ctx, AuthLoginInput{Name: pending.Name, Secret: secret})
		if unauthorized(err) {
			secret = pending.Secret
			session, err = public.AuthLogin(ctx, AuthLoginInput{Name: pending.Name, Secret: secret})
		}
	}
	if err != nil {
		return Credentials{}, false, err
	}
	if session.ID != pending.ID || session.Name != pending.Name || !playerToken.MatchString(session.Token) {
		return Credentials{}, false, failure(200, "invalid_response")
	}
	current := Credentials{AuthRegisterOutput: AuthRegisterOutput{
		ID: session.ID, Name: session.Name, Secret: secret, Token: session.Token,
	}}
	if save(current) != nil {
		return Credentials{}, false, failure(0, "storage")
	}
	return current, secret == pending.Next, nil
}
