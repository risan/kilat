package store

import "fmt"

type Store struct {
	items []string
	Name  string
}

func Open(name string) *Store {
	return &Store{Name: name}
}

func (s *Store) Add(item string) {
	s.items = append(s.items, item)
	fmt.Println(s.Name, limit)
}
