// Package main does it.
package main

import (
	"fmt"
	str "strings"
)

const (
	StatusOK = iota
	statusBad
)

type Server struct {
	Name    string `json:"name"`
	handler *http.Handler
	items   map[string][]int
	sync.Mutex
}

type Reader interface {
	Read(p []byte) (n int, err error)
}

func (s *Server) Run(ctx context.Context, args ...string) error {
	r := 'x'
	n := '\n'
	raw := `multi
line \n raw`
	for i, v := range args {
		fmt.Printf("%d %s\n", i, v)
	}
	srv := &Server{Name: "x", items: nil}
	if x, ok := srv.items["a"]; ok && x != nil {
		return nil
	}
	a := b * c
	go func() { defer s.Unlock() }()
	return errors.New("bad")
}

func Map[T any](xs []T, f func(T) T) []T {
	var out []T
	return append(out, make([]T, 0, 3)...)
}
