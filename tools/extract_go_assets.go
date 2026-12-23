package main

import (
	"encoding/json"
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"os"
	"path/filepath"
	"sort"
	"strconv"
)

func main() {
	if len(os.Args) != 4 {
		fmt.Fprintln(os.Stderr, "usage: extract_go_assets <page.go> <doc.go> <outdir>")
		os.Exit(2)
	}
	pagePath, docPath, outDir := os.Args[1], os.Args[2], os.Args[3]
	if err := os.MkdirAll(outDir, 0755); err != nil {
		panic(err)
	}
	fset := token.NewFileSet()

	extractStringConst := func(path, want string) string {
		f, err := parser.ParseFile(fset, path, nil, 0)
		if err != nil {
			panic(err)
		}
		found := ""
		ast.Inspect(f, func(n ast.Node) bool {
			vs, ok := n.(*ast.ValueSpec)
			if !ok {
				return true
			}
			for i, name := range vs.Names {
				if name.Name == want && i < len(vs.Values) {
					lit, ok := vs.Values[i].(*ast.BasicLit)
					if ok && lit.Kind == token.STRING {
						s, err := strconv.Unquote(lit.Value)
						if err != nil {
							panic(err)
						}
						found = s
					}
				}
			}
			return true
		})
		if found == "" {
			panic("const not found: " + want)
		}
		return found
	}

	writeStr := func(name, val string) {
		p := filepath.Join(outDir, name)
		if err := os.WriteFile(p, []byte(val), 0644); err != nil {
			panic(err)
		}
		fmt.Printf("%s: %d bytes\n", name, len(val))
	}

	writeStr("page.html", extractStringConst(pagePath, "logViewerHTML"))
	writeStr("doc_zh.html", extractStringConst(docPath, "logViewerDocZH"))
	writeStr("doc_en.html", extractStringConst(docPath, "logViewerDocEN"))

	// enHTMLRepl is [][2]string literal
	f, err := parser.ParseFile(fset, pagePath, nil, 0)
	if err != nil {
		panic(err)
	}
	var pairs [][2]string
	ast.Inspect(f, func(n ast.Node) bool {
		vs, ok := n.(*ast.ValueSpec)
		if !ok {
			return true
		}
		for i, name := range vs.Names {
			if name.Name == "enHTMLRepl" && i < len(vs.Values) {
				cl, ok := vs.Values[i].(*ast.CompositeLit)
				if !ok {
					continue
				}
				for _, elt := range cl.Elts {
					sub, ok := elt.(*ast.CompositeLit)
					if !ok || len(sub.Elts) != 2 {
						continue
					}
					a, _ := strconv.Unquote(sub.Elts[0].(*ast.BasicLit).Value)
					b, _ := strconv.Unquote(sub.Elts[1].(*ast.BasicLit).Value)
					pairs = append(pairs, [2]string{a, b})
				}
			}
		}
		return true
	})
	if len(pairs) == 0 {
		panic("enHTMLRepl not found")
	}
	sort.Slice(pairs, func(i, j int) bool { return len(pairs[i][0]) > len(pairs[j][0]) })
	data, err := json.MarshalIndent(pairs, "", "  ")
	if err != nil {
		panic(err)
	}
	outPath := filepath.Join(outDir, "en_html_repl.json")
	if err := os.WriteFile(outPath, data, 0644); err != nil {
		panic(err)
	}
	fmt.Printf("en_html_repl.json: %d pairs, %d bytes\n", len(pairs), len(data))
}
