import RustybotKit
import SwiftUI

/// Preset menu for the editable Base URL draft. Selecting a preset only writes
/// that preset's URL into `baseUrl`; it never saves settings or probes a host.
struct ProviderHostPicker: View {
    @Environment(\.loc) private var loc
    @Binding var baseUrl: String

    /// The picker's selection is derived from the URL draft, not stored
    /// separately, so typing and preset selection stay in sync.
    private var selection: Binding<String> {
        Binding(
            get: { ProviderPreset.matching(baseUrl)?.id ?? ProviderPreset.customID },
            set: { id in
                // "Custom…" is a state, not an action; a custom host is
                // entered by editing the Base URL field.
                guard let preset = ProviderPreset.all.first(where: { $0.id == id })
                else { return }
                baseUrl = preset.baseURL
            }
        )
    }

    var body: some View {
        Picker(loc.t("Host"), selection: selection) {
            ForEach(ProviderPreset.local) { preset in
                Text(loc.t(preset.name)).tag(preset.id)
            }
            Divider()
            ForEach(ProviderPreset.cloud) { preset in
                Text(loc.t(preset.name)).tag(preset.id)
            }
            Divider()
            Text(loc.t("Custom…")).tag(ProviderPreset.customID)
        }
        .pickerStyle(.menu)
    }
}
