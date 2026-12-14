package tools

import (
	"fmt"
	"os"
	"strings"
)

type Box struct{ v int }

func (b *Box) Get() int {
	return b.v
}

func (b *Box) Inc() {
	b.v++
}

func (b *Box) Dec() {
	b.v--
}

func One() int {
	return 1
}

func Args() []string {
	return os.Args
}

func Upper(s string) string {
	return strings.ToUpper(s)
}
