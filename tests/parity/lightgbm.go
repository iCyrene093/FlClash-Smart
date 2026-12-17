// Test-only accessors, copied into the temporary mihomo source tree.
package lightgbm

import "github.com/metacubex/mihomo/component/smart"

func (m *WeightModel) ParityLoad(path string) error { return m.loadModel(path) }
func (m *WeightModel) ParityFeatures(i *smart.ModelInput) ([]float64, []float64, float64) {
	raw := prepareFeatures(i)
	scaled := m.transforms.ApplyTransforms(raw)
	return raw, scaled, m.model.PredictSingle(scaled, 0)
}
func ParityCollector(path string) *DataCollector {
	return &DataCollector{dataPath: path, smartCollectorSize: defaultSmartCollectorSize}
}

func (m *WeightModel) ParityPredict(features []float64) float64 {
	return m.model.PredictSingle(m.transforms.ApplyTransforms(features), 0)
}
