package platform

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestPortGoldenPlatform(t *testing.T) {
	outDir := os.Getenv("PORT_GOLDEN_OUT")
	if outDir == "" {
		t.Skip("PORT_GOLDEN_OUT not set")
	}
	f, err := os.Create(filepath.Join(outDir, "platform__pure.jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	enc := json.NewEncoder(f)

	var rows []map[string]any
	noProxyVals := []string{
		"", "localhost", "127.0.0.1", "::1", "LOCALHOST", "127.0.0.1,localhost", "example.com,127.0.0.1",
		".127.0.0.1", "*", "10.0.0.0/8", "127.0.0.1:8080", "[::1]", " ::1 ", "foo,localhost:8080",
		"no_proxy.example", "127.0.0.0/8", "192.168.1.1, 127.0.0.1",
	}
	for _, v := range noProxyVals {
		rows = append(rows, map[string]any{"kind": "no_proxy", "in": v, "out": noProxyCoversLoopback(v)})
	}
	overrideVals := []string{
		"", "localhost", "127.0.0.1", "<local>", "<local>;10.*", "10.*;<local>", "*.local", "127.0.0.1;localhost",
		"<LOCAL>", "127.0.0.*", "192.168.*", "example.com", "foo;bar;<local>",
	}
	for _, v := range overrideVals {
		rows = append(rows, map[string]any{"kind": "proxy_override", "in": v, "out": proxyOverrideCoversLoopback(v)})
	}
	scutilCases := []string{
		"", "<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 7890\n}",
		"<dictionary> {\n  HTTPEnable : 0\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 7890\n}",
		"<dictionary> {\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : 7891\n}",
		"<dictionary> {\n  HTTPSEnable : 1\n  HTTPSProxy : 10.0.0.2\n  HTTPSPort : 8888\n}",
		"<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : 192.168.1.5\n  HTTPPort : 8080\n}",
		"<dictionary> {\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : http://pac.example/pac\n}",
	}
	for _, s := range scutilCases {
		b, d := scutilProxyEnabled(s)
		rows = append(rows, map[string]any{"kind": "scutil", "in": s, "enabled": b, "detail": d})
	}
	regCases := []string{
		"", "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\r\n    ProxyEnable    REG_DWORD    0x1\r\n",
		"HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\r\n    ProxyServer    REG_SZ    127.0.0.1:7890\r\n",
		"    ProxyOverride    REG_SZ    <local>;10.*\r\n",
		"    ProxyEnable    REG_DWORD    0x0",
		"    NO_PROXY    REG_SZ    localhost,127.0.0.1\n",
	}
	for _, s := range regCases {
		for _, name := range []string{"ProxyEnable", "ProxyServer", "ProxyOverride", "NO_PROXY"} {
			rows = append(rows, map[string]any{"kind": "reg", "name": name, "in": s, "out": regQueryValueData(s, name)})
		}
	}
	for _, listen := range []string{"", "127.0.0.1:8081", "127.0.0.1:8081,extra", "localhost:9090"} {
		risk, detail := detectHijackRisk(listen)
		rows = append(rows, map[string]any{"kind": "hijack_os", "listen": listen, "risk": risk, "detail": detail})
	}
	for _, r := range rows {
		if err := enc.Encode(r); err != nil {
			t.Fatal(err)
		}
	}
}
