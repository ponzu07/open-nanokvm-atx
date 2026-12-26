package storage

import "os"

type Service struct{}

func NewService() *Service {
	_ = os.Remove(sentinelPath)
	removeParts(0)
	return &Service{}
}
