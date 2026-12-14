package tools

import (
	"fmt"
	"strings"
)

type Box struct{ v int }

func (b *Box) Get() int {
	return b.v
}

func (b *Box) Dec() {
	b.v--
}

func One() int {
	return 1
}

func Upper(s string) string {
	return strings.ToUpper(s)
}
