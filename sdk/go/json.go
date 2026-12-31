package keldryon

import (
	"bytes"
	"encoding/json"
	"io"
	"math"
	"reflect"
	"strings"
	"unicode/utf8"
)

// JSON carries an arbitrary JSON value, including null. Use json.Marshal for game data.
type JSON = json.RawMessage

// Ptr sets an optional or nullable argument, including an explicit zero value.
func Ptr[T any](v T) *T { return &v }

const (
	maxNumber   = 1<<53 - 1
	maxRequest  = 16 << 10
	maxResponse = 4 << 20
)

func positiveInteger(id float64) bool { return id > 0 && id <= maxNumber && id == math.Trunc(id) }

// Reject invalid strings before encoding/json silently replaces their bytes.
func validText(v reflect.Value) bool {
	switch v.Kind() {
	case reflect.String:
		return utf8.ValidString(v.String())
	case reflect.Pointer:
		return v.IsNil() || validText(v.Elem())
	case reflect.Struct:
		for i := range v.NumField() {
			if !validText(v.Field(i)) {
				return false
			}
		}
	case reflect.Slice:
		if v.Type() == reflect.TypeFor[JSON]() {
			return utf8.Valid(v.Bytes())
		}
		for i := range v.Len() {
			if !validText(v.Index(i)) {
				return false
			}
		}
	}
	return true
}

func encode(value any, limit int) ([]byte, error) {
	if !validText(reflect.ValueOf(value)) {
		return nil, failure(0, "invalid_input")
	}
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	if enc.Encode(value) != nil {
		return nil, failure(0, "invalid_input")
	}
	raw := bytes.TrimSuffix(buf.Bytes(), []byte{'\n'})
	if len(raw) > limit || !matches(raw, reflect.TypeOf(value)) {
		return nil, failure(0, "invalid_input")
	}
	return raw, nil
}

func decode[T any](raw []byte) (T, bool) {
	var out T
	if !matches(raw, reflect.TypeFor[T]()) || json.Unmarshal(raw, &out) != nil {
		var zero T
		return zero, false
	}
	return out, true
}

// Unmarshal alone accepts duplicate and case-folded keys, missing fields,
// and null for primitives. Inspect tokens against the same generated tags first.
func matches(raw []byte, typ reflect.Type) bool {
	d := json.NewDecoder(bytes.NewReader(raw))
	if !utf8.Valid(raw) || !matchValue(d, typ, 0) {
		return false
	}
	_, err := d.Token()
	return err == io.EOF
}

// A nil type means arbitrary JSON. Still check duplicate keys and every number.
func matchValue(d *json.Decoder, typ reflect.Type, depth int) bool {
	token, err := d.Token()
	if err != nil || depth > 128 {
		return false
	}
	if typ != nil && typ.Kind() == reflect.Pointer {
		if token == nil {
			return true
		}
		typ = typ.Elem()
	}
	if typ == reflect.TypeFor[JSON]() {
		typ = nil
	}
	switch t := token.(type) {
	case json.Delim:
		switch t {
		case '{':
			return matchObject(d, typ, depth)
		case '[':
			if typ != nil {
				if typ.Kind() != reflect.Slice {
					return false
				}
				typ = typ.Elem()
			}
			for d.More() {
				if !matchValue(d, typ, depth+1) {
					return false
				}
			}
			end, err := d.Token()
			return err == nil && end == json.Delim(']')
		}
		return false
	case float64:
		if math.Abs(t) > maxNumber {
			return false
		}
	}
	return typ == nil || reflect.TypeOf(token) == typ
}

func matchObject(d *json.Decoder, typ reflect.Type, depth int) bool {
	type field struct {
		kind     reflect.Type
		optional bool
	}
	fields := make(map[string]field)
	if typ != nil {
		if typ.Kind() != reflect.Struct {
			return false
		}
		for i := range typ.NumField() {
			f := typ.Field(i)
			name, _, optional := strings.Cut(f.Tag.Get("json"), ",omitempty")
			kind := f.Type
			if optional {
				kind = kind.Elem()
			}
			fields[name] = field{kind, optional}
		}
	}
	for d.More() {
		key, err := d.Token()
		name, ok := key.(string)
		if err != nil || !ok {
			return false
		}
		f, listed := fields[name]
		if typ == nil {
			if listed {
				return false
			}
			fields[name] = field{optional: true} // remember raw JSON keys
		} else {
			if !listed {
				return false
			}
			delete(fields, name) // duplicates will be rejected as unknown
		}
		if !matchValue(d, f.kind, depth+1) {
			return false
		}
	}
	for _, f := range fields {
		if !f.optional {
			return false
		}
	}
	end, err := d.Token()
	return err == nil && end == json.Delim('}')
}
