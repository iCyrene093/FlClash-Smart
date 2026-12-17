// Test-only driver copied into component/smart/lightgbm.
package lightgbm

import (
	"encoding/binary"
	"fmt"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestConcordBenchmark(t *testing.T) {
	path := os.Getenv("PARITY_MODEL")
	start := time.Now()
	model := &WeightModel{}
	if err := model.ParityLoad(path); err != nil {
		t.Fatal(err)
	}
	fmt.Println("Go read+parse", time.Since(start))
	f, err := os.Open(filepath.Join(os.Getenv("PARITY_DIR"), "inputs.bin"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	rows := make([][32]float64, 10000)
	if err := binary.Read(f, binary.LittleEndian, rows); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 6; i++ {
		start := time.Now()
		sum := 0.
		for j := range rows {
			sum += model.ParityPredict(rows[j][:])
		}
		fmt.Printf("Go run %d total %s sum %.9f\n", i, time.Since(start), sum)
	}
}
