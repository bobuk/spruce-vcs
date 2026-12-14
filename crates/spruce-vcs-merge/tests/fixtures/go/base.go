package tools

import (
	"fmt"
)

type Box struct{ v int }

func (b *Box) Get() int {
	return b.v
}

func One() int {
	return 1
}
