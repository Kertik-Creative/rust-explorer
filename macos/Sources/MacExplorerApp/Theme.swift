import AppKit

struct ExplorerTheme {
    let isDark: Bool
    let surfaceBase: NSColor
    let surfaceSecondary: NSColor
    let tabActive: NSColor
    let tabHover: NSColor
    let chromeBg: NSColor
    let addressPill: NSColor
    let addressPillHover: NSColor
    let controlHover: NSColor
    let rowHover: NSColor
    let rowSelected: NSColor
    let rowSelectedInactive: NSColor
    let textPrimary: NSColor
    let textSecondary: NSColor
    let textDisabled: NSColor
    let borderHairline: NSColor
    let accent: NSColor
    let driveBarTrack: NSColor
    let driveBarFill: NSColor
    let driveBarCritical: NSColor
    let folderAmber: NSColor

    static func current(for appearance: NSAppearance? = nil) -> ExplorerTheme {
        let eff = appearance ?? NSApp?.effectiveAppearance ?? NSAppearance(named: .darkAqua)!
        let isDark = eff.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        let accent = NSColor.controlAccentColor

        if isDark {
            let chrome = nsColor(0xFF2C_2C2C)
            return ExplorerTheme(
                isDark: true,
                surfaceBase: nsColor(0xFF20_2020),
                surfaceSecondary: nsColor(0xFF1C_1C1C),
                tabActive: chrome,
                tabHover: nsColor(0x0FFF_FFFF),
                chromeBg: chrome,
                addressPill: nsColor(0xFF33_3333),
                addressPillHover: nsColor(0xFF3D_3D3D),
                controlHover: nsColor(0x14FF_FFFF),
                rowHover: nsColor(0x0FFF_FFFF),
                rowSelected: accent.withAlphaComponent(0.28),
                rowSelectedInactive: nsColor(0x1AFF_FFFF),
                textPrimary: nsColor(0xFFFF_FFFF),
                textSecondary: nsColor(0xFFA0_A0A0),
                textDisabled: nsColor(0xFF66_6666),
                borderHairline: nsColor(0xFF38_3838),
                accent: accent,
                driveBarTrack: nsColor(0xFF3D_3D3D),
                driveBarFill: nsColor(0xFF26_A0DA),
                driveBarCritical: nsColor(0xFFDA_2626),
                folderAmber: nsColor(0xFFFF_B900)
            )
        } else {
            let chrome = nsColor(0xFFF7_F7F7)
            return ExplorerTheme(
                isDark: false,
                surfaceBase: nsColor(0xFFFF_FFFF),
                surfaceSecondary: nsColor(0xFFF3_F3F3),
                tabActive: chrome,
                tabHover: nsColor(0x0A00_0000),
                chromeBg: chrome,
                addressPill: nsColor(0xFFFF_FFFF),
                addressPillHover: nsColor(0xFFF0_F0F0),
                controlHover: nsColor(0x0F00_0000),
                rowHover: nsColor(0x0A00_0000),
                rowSelected: accent.withAlphaComponent(0.20),
                rowSelectedInactive: nsColor(0x1400_0000),
                textPrimary: nsColor(0xFF1A_1A1A),
                textSecondary: nsColor(0xFF5C_5C5C),
                textDisabled: nsColor(0xFF9E_9E9E),
                borderHairline: nsColor(0xFFE5_E5E5),
                accent: accent,
                driveBarTrack: nsColor(0xFFE0_E0E0),
                driveBarFill: nsColor(0xFF26_A0DA),
                driveBarCritical: nsColor(0xFFDA_2626),
                folderAmber: nsColor(0xFFFF_B900)
            )
        }
    }

    static func nsColor(_ argb: UInt32) -> NSColor {
        let a = CGFloat((argb >> 24) & 0xFF) / 255.0
        let r = CGFloat((argb >> 16) & 0xFF) / 255.0
        let g = CGFloat((argb >> 8) & 0xFF) / 255.0
        let b = CGFloat(argb & 0xFF) / 255.0
        return NSColor(srgbRed: r, green: g, blue: b, alpha: a)
    }
}
