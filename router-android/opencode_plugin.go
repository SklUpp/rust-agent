package main

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	sdkconfig "github.com/router-for-me/CLIProxyAPI/v8/sdk/config"
	"gopkg.in/yaml.v3"
)

// openCodeGoPluginID is the community plugin ID (dillonzq/cpa-opencode-go).
const openCodeGoPluginID = "cpa-opencode-go"

// openCodeGoPluginFile is the embedded plugin binary file name.
const openCodeGoPluginFile = "cpa-opencode-go.so"

// envOpenCodeGoPluginGate explicitly enables or disables the embedded
// OpenCode Go plugin: "1" forces it on, "0" forces it off. When unset, a
// non-empty OPENCODE_GO_API_KEY (or an enabled plugin config entry) turns it on.
const envOpenCodeGoPluginGate = "ARAGENT_OPENCODE_GO_PLUGIN"

// envOpenCodeGoAPIKey carries the OpenCode Go API key consumed by the plugin
// through the injected ${OPENCODE_GO_API_KEY} config reference. Its value is
// never logged.
const envOpenCodeGoAPIKey = "OPENCODE_GO_API_KEY"

// openCodeGoPluginEnvEnabled reports the gate state from the environment:
// "1" is on and explicit, "0" is off and explicit, and an unset (or empty)
// gate infers "on" from a non-empty OPENCODE_GO_API_KEY.
func openCodeGoPluginEnvEnabled() (on, explicit bool) {
	gate, present := os.LookupEnv(envOpenCodeGoPluginGate)
	switch strings.TrimSpace(gate) {
	case "1":
		return true, true
	case "0":
		return false, true
	}
	if present && strings.TrimSpace(gate) != "" {
		// Unknown gate values are not a request to enable the plugin.
		return false, true
	}
	return strings.TrimSpace(os.Getenv(envOpenCodeGoAPIKey)) != "", false
}

// openCodeGoPluginConfigEnabled reports whether the parsed config enables the
// cpa-opencode-go plugin instance.
func openCodeGoPluginConfigEnabled(cfg *sdkconfig.Config) bool {
	if cfg == nil {
		return false
	}
	inst, ok := cfg.Plugins.Configs[openCodeGoPluginID]
	return ok && inst.Enabled != nil && *inst.Enabled
}

// openCodeGoPluginEnabled resolves the plugin gate: an explicit environment
// gate wins, otherwise a non-empty API key or an enabled config entry turns
// the plugin on.
func openCodeGoPluginEnabled(cfg *sdkconfig.Config) bool {
	on, explicit := openCodeGoPluginEnvEnabled()
	if explicit {
		return on
	}
	return on || openCodeGoPluginConfigEnabled(cfg)
}

// openCodeGoPluginPath is where the embedded plugin binary is extracted,
// under the enforced plugins directory.
func openCodeGoPluginPath(pluginsDir string) string {
	return filepath.Join(pluginsDir, "android", "arm64", openCodeGoPluginFile)
}

// setOpenCodeGoPluginInstanceEnabled sets the enabled flag of an existing
// cpa-opencode-go instance in place (copy-mutate; the internal config type
// is not named here). The instance Raw node may lag behind Enabled until
// the YAML stage rewrites it on a later start; the in-memory value is
// authoritative for this run.
func setOpenCodeGoPluginInstanceEnabled(cfg *sdkconfig.Config, enabled bool) {
	if cfg == nil {
		return
	}
	inst, ok := cfg.Plugins.Configs[openCodeGoPluginID]
	if !ok {
		return
	}
	inst.Enabled = &enabled
	cfg.Plugins.Configs[openCodeGoPluginID] = inst
}

// extractOpenCodeGoPlugin writes the embedded plugin binary under
// <pluginsDir>/android/arm64/ and reports whether a binary is present
// there afterwards. A missing embedded binary (non-Android builds) is a no-op.
func extractOpenCodeGoPlugin(pluginsDir string) (bool, error) {
	if len(opencodePluginBinary) == 0 {
		return false, nil
	}
	dir := filepath.Dir(openCodeGoPluginPath(pluginsDir))
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return false, fmt.Errorf("create plugin dir: %w", err)
	}
	dest := filepath.Join(dir, openCodeGoPluginFile)
	if existing, err := os.ReadFile(dest); err == nil && bytes.Equal(existing, opencodePluginBinary) {
		return true, nil
	}
	// Missing, unreadable, or stale destination: replace it atomically.
	tmp, err := os.CreateTemp(dir, ".tmp-*")
	if err != nil {
		return false, fmt.Errorf("create temp plugin file: %w", err)
	}
	tmpName := tmp.Name()
	cleanup := func() {
		_ = tmp.Close()
		_ = os.Remove(tmpName)
	}
	if _, err := tmp.Write(opencodePluginBinary); err != nil {
		cleanup()
		return false, fmt.Errorf("write temp plugin file: %w", err)
	}
	if err := tmp.Chmod(0o700); err != nil {
		cleanup()
		return false, fmt.Errorf("chmod temp plugin file: %w", err)
	}
	if err := tmp.Close(); err != nil {
		_ = os.Remove(tmpName)
		return false, fmt.Errorf("close temp plugin file: %w", err)
	}
	if err := os.Rename(tmpName, dest); err != nil {
		_ = os.Remove(tmpName)
		return false, fmt.Errorf("install plugin file: %w", err)
	}
	return true, nil
}

// injectOpenCodeGoPluginConfig reconciles the cpa-opencode-go entry with
// the environment gate at the YAML level:
//   - explicit "1": an existing entry's enabled is rewritten to true, a
//     missing entry is added referencing ${OPENCODE_GO_API_KEY};
//   - explicit "0": an existing entry's enabled is rewritten to false (the
//     entry is kept); without an entry the input is untouched;
//   - unset with an API key: a missing entry is added, an existing entry is
//     left alone.
//
// Any parse or marshal failure leaves the input untouched, so a bad config
// still fails later in the regular parser instead of here.
func injectOpenCodeGoPluginConfig(configBytes []byte) []byte {
	on, _ := openCodeGoPluginEnvEnabled()
	gate := strings.TrimSpace(os.Getenv(envOpenCodeGoPluginGate))
	forcedOn := gate == "1"
	forcedOff := gate == "0"
	if !forcedOn && !forcedOff && !on {
		return configBytes
	}

	var doc yaml.Node
	if err := yaml.Unmarshal(configBytes, &doc); err != nil {
		return configBytes
	}
	if doc.Kind != yaml.DocumentNode || len(doc.Content) == 0 {
		return configBytes
	}
	root := doc.Content[0]
	if root == nil || root.Kind != yaml.MappingNode {
		return configBytes
	}
	marshalDoc := func() []byte {
		out, err := yaml.Marshal(&doc)
		if err != nil || len(bytes.TrimSpace(out)) == 0 {
			return configBytes
		}
		return out
	}

	if forcedOff {
		plugins := findYAMLMapValue(root, "plugins")
		configs := findYAMLMapValue(plugins, "configs")
		entry := findYAMLMapValue(configs, openCodeGoPluginID)
		if entry == nil || !setYAMLBoolValue(entry, "enabled", false) {
			return configBytes
		}
		return marshalDoc()
	}

	plugins := findYAMLMapValue(root, "plugins")
	if plugins == nil {
		plugins = &yaml.Node{Kind: yaml.MappingNode, Tag: "!!map"}
		root.Content = append(root.Content,
			scalarYAMLNode("plugins", "!!str"), plugins)
	} else if plugins.Kind != yaml.MappingNode {
		if plugins.Tag != "!!null" {
			return configBytes
		}
		plugins.Kind = yaml.MappingNode
		plugins.Tag = "!!map"
		plugins.Value = ""
		plugins.Content = nil
	}

	configs := findYAMLMapValue(plugins, "configs")
	if configs == nil {
		configs = &yaml.Node{Kind: yaml.MappingNode, Tag: "!!map"}
		plugins.Content = append(plugins.Content,
			scalarYAMLNode("configs", "!!str"), configs)
	} else if configs.Kind != yaml.MappingNode {
		if configs.Tag != "!!null" {
			return configBytes
		}
		configs.Kind = yaml.MappingNode
		configs.Tag = "!!map"
		configs.Value = ""
		configs.Content = nil
	}

	if existing := findYAMLMapValue(configs, openCodeGoPluginID); existing != nil {
		if !forcedOn {
			return configBytes
		}
		if !setYAMLBoolValue(existing, "enabled", true) {
			return configBytes
		}
		return marshalDoc()
	}

	apiKey := &yaml.Node{
		Kind: yaml.MappingNode,
		Tag:  "!!map",
		Content: []*yaml.Node{
			scalarYAMLNode("value", "!!str"),
			scalarYAMLNode("${"+envOpenCodeGoAPIKey+"}", "!!str"),
		},
	}
	entry := &yaml.Node{
		Kind: yaml.MappingNode,
		Tag:  "!!map",
		Content: []*yaml.Node{
			scalarYAMLNode("enabled", "!!str"),
			scalarYAMLNode("true", "!!bool"),
			scalarYAMLNode("api-keys", "!!str"),
			{Kind: yaml.SequenceNode, Tag: "!!seq", Content: []*yaml.Node{apiKey}},
		},
	}
	configs.Content = append(configs.Content,
		scalarYAMLNode(openCodeGoPluginID, "!!str"), entry)

	return marshalDoc()
}

// setYAMLBoolValue sets mapping[key] to a !!bool scalar, updating the
// existing scalar node in place or appending a new key. It reports false
// when the mapping or an existing value has an unexpected shape.
func setYAMLBoolValue(mapping *yaml.Node, key string, value bool) bool {
	if mapping == nil || mapping.Kind != yaml.MappingNode {
		return false
	}
	text := "false"
	if value {
		text = "true"
	}
	if v := findYAMLMapValue(mapping, key); v != nil {
		if v.Kind != yaml.ScalarNode {
			return false
		}
		v.Value = text
		v.Tag = "!!bool"
		v.Style = 0
		return true
	}
	mapping.Content = append(mapping.Content,
		scalarYAMLNode(key, "!!str"), scalarYAMLNode(text, "!!bool"))
	return true
}

// findYAMLMapValue returns the value node for key in a mapping node, or nil.
func findYAMLMapValue(mapping *yaml.Node, key string) *yaml.Node {
	if mapping == nil || mapping.Kind != yaml.MappingNode {
		return nil
	}
	for i := 0; i+1 < len(mapping.Content); i += 2 {
		if k := mapping.Content[i]; k != nil && k.Kind == yaml.ScalarNode && k.Value == key {
			return mapping.Content[i+1]
		}
	}
	return nil
}

func scalarYAMLNode(value, tag string) *yaml.Node {
	return &yaml.Node{Kind: yaml.ScalarNode, Tag: tag, Value: value}
}
