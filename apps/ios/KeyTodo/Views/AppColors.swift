import SwiftUI
import UIKit

/// HTMLモックのカラーパレットに対応する色。
enum AppColors {
    static func dynamic(light: UInt, dark: UInt) -> Color {
        Color(uiColor: UIColor { traits in
            UIColor(rgb: traits.userInterfaceStyle == .dark ? dark : light)
        })
    }

    /// ヘッダ背景(黄)
    static let field = dynamic(light: 0xFFD60A, dark: 0x352B02)
    /// ヘッダ上の文字
    static let onField = dynamic(light: 0x1A1710, dark: 0xFFE998)
    /// タグ・カテゴリチップ背景
    static let tag = dynamic(light: 0xFFFFFF, dark: 0x54470D)
    /// 選択状態の背景
    static let selected = dynamic(light: 0x1A1710, dark: 0xFFD60A)
    /// 選択状態の文字
    static let onSelected = dynamic(light: 0xFFD60A, dark: 0x1A1710)

    static let background = dynamic(light: 0xFFFFFF, dark: 0x16140E)
    static let ink = dynamic(light: 0x1A1710, dark: 0xF6F0DD)
    static let sub = dynamic(light: 0x686152, dark: 0xB0A88F)
    static let line = dynamic(light: 0xE9E4D6, dark: 0x353020)
    static let soft = dynamic(light: 0xF6F2E6, dark: 0x25221A)
    static let red = dynamic(light: 0xC81E0C, dark: 0xFF8370)
    /// トースト
    static let toast = dynamic(light: 0x1A1710, dark: 0xF6F0DD)
    static let onToast = dynamic(light: 0xFFFFFF, dark: 0x16140E)
}

private extension UIColor {
    convenience init(rgb: UInt) {
        self.init(
            red: CGFloat((rgb >> 16) & 0xFF) / 255,
            green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255,
            alpha: 1
        )
    }
}
