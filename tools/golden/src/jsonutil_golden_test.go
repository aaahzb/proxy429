package jsonutil

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func pgWriteJSONL(t *testing.T, name string, rows []map[string]any) {
	t.Helper()
	outDir := os.Getenv("PORT_GOLDEN_OUT")
	if outDir == "" {
		t.Fatal("PORT_GOLDEN_OUT required")
	}
	f, err := os.Create(filepath.Join(outDir, name+".jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	enc := json.NewEncoder(f)
	for _, r := range rows {
		if err := enc.Encode(r); err != nil {
			t.Fatal(err)
		}
	}
}

func pgTry(f func() any) (res any) {
	defer func() {
		if r := recover(); r != nil {
			res = map[string]any{"__panic__": true}
		}
	}()
	return f()
}

func TestPortGoldenJSONUtil(t *testing.T) {
	if os.Getenv("PORT_GOLDEN_OUT") == "" {
		t.Skip("PORT_GOLDEN_OUT not set")
	}
	corpusRaw, err := os.ReadFile(os.Getenv("PORT_GOLDEN_CORPUS"))
	if err != nil {
		t.Fatal(err)
	}
	var corpus struct {
		JSONDocs []string `json:"json_docs"`
	}
	if err := json.Unmarshal(corpusRaw, &corpus); err != nil {
		t.Fatal(err)
	}

	// 1. LocateTopFields
	var locRows []map[string]any
	for _, doc := range corpus.JSONDocs {
		doc := doc
		res := pgTry(func() any {
			spans, ok := LocateTopFields([]byte(doc))
			if spans == nil {
				spans = []FieldSpan{}
			}
			return map[string]any{"ok": ok, "spans": spans}
		})
		locRows = append(locRows, map[string]any{"in_b64": b64s(doc), "want": res})
	}
	pgWriteJSONL(t, "jsonutil__locate_top_fields", locRows)

	// 2. SetTopLevelJSONValue
	keys := []string{"model", "stream", "thinking", "ui_lang", "absentKey"}
	type rvSpec struct {
		label string
		raw   []byte
	}
	rvs := []rvSpec{
		{"nil_delete", nil},
		{"null", []byte("null")},
		{"str", []byte(`"val-x"`)},
		{"obj", []byte(`{"type":"disabled"}`)},
		{"bool", []byte(`true`)},
	}
	var setRows []map[string]any
	for _, doc := range corpus.JSONDocs {
		for _, key := range keys {
			for _, rv := range rvs {
				doc, key, rv := doc, key, rv
				res := pgTry(func() any {
					out, ok := SetTopLevelJSONValue([]byte(doc), key, rv.raw)
					return map[string]any{"ok": ok, "out_b64": b64b(out)}
				})
				setRows = append(setRows, map[string]any{
					"in_b64": b64s(doc), "key": key, "raw_label": rv.label,
					"has_raw": rv.raw != nil, "want": res,
				})
			}
		}
	}
	pgWriteJSONL(t, "jsonutil__set_top_level", setRows)

	// 3. Scalar helpers
	var helperRows []map[string]any
	vals := []any{
		nil, true, false, float64(0), float64(42), float64(-17), float64(3.99), float64(1e18),
		json.Number("123"), json.Number("-456"), json.Number("1.5"), json.Number("bad"),
		"str", "123", 7, int64(99),
		[]any{1, 2}, map[string]any{"k": "v", "n": 5},
	}
	for i, v := range vals {
		v := v
		res := pgTry(func() any {
			asObj := AsObj(v)
			if asObj == nil {
				// keep null distinct
			}
			return map[string]any{
				"to_int64": ToInt64(v),
				"as_obj":   asObj,
				"as_arr":   AsArr(v),
				"as_str":   AsStr(v),
			}
		})
		// Also round-trip v via json.Unmarshal to get pure JSON-decoded value
		b, _ := json.Marshal(v)
		var jv any
		_ = json.Unmarshal(b, &jv)
		resJSON := pgTry(func() any {
			m := map[string]any{"x": jv}
			return map[string]any{
				"to_int64": ToInt64(jv),
				"as_obj":   AsObj(jv),
				"as_arr":   AsArr(jv),
				"as_str":   AsStr(jv),
				"obj_str":  ObjStr(m, "x"),
			}
		})
		helperRows = append(helperRows, map[string]any{"idx": i, "v_json": jv, "go_typed": res, "json_decoded": resJSON})
	}
	pgWriteJSONL(t, "jsonutil__helpers", helperRows)
}
