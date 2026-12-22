package jsonutil

import "encoding/base64"

func b64s(s string) string { return base64.StdEncoding.EncodeToString([]byte(s)) }
func b64b(b []byte) string { return base64.StdEncoding.EncodeToString(b) }
