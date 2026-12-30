package main

import (
	"fmt"

	db "example.com/shop/store"
	"example.com/shop/store"
)

func main() {
	s := store.Open("a")
	s.Add("b")
	var other *db.Store
	if s := other; s != nil {
		fmt.Println(s)
	}
	for i := range []int{1} {
		fmt.Println(i, s)
	}
}

func Map[T any](items []T) []T { return items }
