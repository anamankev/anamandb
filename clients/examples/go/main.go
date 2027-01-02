package main

import (
	"context"
	"fmt"
	"log"

	"hopdb"
)

type Suggestion struct {
	Name   string
	Shared int
}

func main() {
	db := hopdb.Connect("http://127.0.0.1:7979")
	r, err := db.Query(context.Background(), `
		MATCH (a:Person {id: $id})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)
		WHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a
		RETURN c.name AS name, count(b) AS shared
		ORDER BY shared DESC, name LIMIT 3`, hopdb.Params{"id": 7})
	if err != nil {
		log.Fatal(err)
	}
	var people []Suggestion
	if err := r.Scan(&people); err != nil {
		log.Fatal(err)
	}
	fmt.Println(people)
	fmt.Println(r.Trace)
}
