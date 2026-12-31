package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"net/http"
	"os"
	"strconv"
	"time"
)

type Object = map[string]any

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func rpc(op string, body Object, token string) Object {
	port := 7350
	if s := os.Getenv("PORT"); s != "" {
		n, err := strconv.ParseUint(s, 10, 16)
		check(err)
		port = int(n)
	}
	url := fmt.Sprintf("http://127.0.0.1:%d/v1/rpc/%s", port, op)
	payload, err := json.Marshal(body)
	check(err)
	req, err := http.NewRequest("POST", url, bytes.NewReader(payload))
	check(err)
	req.Header.Set("Content-Type", "application/json")
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	client := http.Client{Timeout: 10 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	res, err := client.Do(req)
	check(err)
	defer res.Body.Close()
	if res.StatusCode != 200 {
		panic(res.Status)
	}
	var result Object
	check(json.NewDecoder(res.Body).Decode(&result))
	return result
}

func main() {
	player := rpc("auth.register", Object{"name": "example_go"}, "")
	token := player["token"].(string)
	id := player["id"]
	save := Object{"owner_id": id, "version": 0, "data": Object{"level": 1}}
	rpc("profile.put", save, token)
	profile := rpc("profile.get", Object{"owner_id": id}, token)
	rpc("auth.logout", Object{}, token)
	fmt.Printf("level=%v\n", profile["data"].(Object)["level"])
}
