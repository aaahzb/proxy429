package proxy

import "sync"

// bodyCapture hands an upstream handler's request body to the test goroutine through a mutex: the HTTP
// roundtrip alone is not a happens-before edge, so the plain-variable form races under -race.
type bodyCapture struct {
	mu   sync.Mutex
	body string
}

func (c *bodyCapture) set(b []byte) {
	c.mu.Lock()
	c.body = string(b)
	c.mu.Unlock()
}

func (c *bodyCapture) get() string {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.body
}
