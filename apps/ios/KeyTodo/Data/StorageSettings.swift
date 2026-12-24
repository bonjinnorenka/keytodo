import Foundation
import Security

/// S3互換ストレージへの接続設定。R2以外のエンドポイントも指定できる。
/// シークレットはKeychainに保存し、バイナリやリポジトリには埋め込まない。
/// 生成バインディングの `ConnectionSettings` と衝突しないよう `StorageSettings` とする。
struct StorageSettings: Codable, Sendable, Hashable {
    enum AddressingStyle: String, Codable, Sendable, CaseIterable {
        /// `https://endpoint/bucket/key`
        case path
        /// `https://bucket.endpoint/key`
        case virtualHosted
    }

    enum CopyMode: String, Codable, Sendable, CaseIterable {
        case auto
        case native
        case getPut
    }

    var endpoint: String
    var region: String
    var bucket: String
    var accessKeyId: String
    var secretAccessKey: String
    var sessionToken: String?
    /// この下に `v1/` を置く。空ならバケット直下。既定 `keytodo`。
    var rootPrefix: String
    var addressingStyle: AddressingStyle
    var copyMode: CopyMode
    /// 日付のみ/オフセットなしの期限を解釈するIANAタイムゾーン名。
    var timeZone: String

    /// Cloudflare R2の例。
    static let r2Example = StorageSettings(
        endpoint: "https://<ACCOUNT_ID>.r2.cloudflarestorage.com",
        region: "auto",
        bucket: "keytodo",
        accessKeyId: "",
        secretAccessKey: "",
        sessionToken: nil,
        rootPrefix: "keytodo",
        addressingStyle: .path,
        copyMode: .auto,
        timeZone: "Asia/Tokyo"
    )

    /// 既定値。タイムゾーンは端末のものを使う。
    static var `default`: StorageSettings {
        var settings = r2Example
        settings.timeZone = TimeZone.current.identifier
        return settings
    }

    /// 設定が最低限そろっているか(キー類が空でない)。
    var isComplete: Bool {
        !endpoint.isEmpty && !region.isEmpty && !bucket.isEmpty
            && !accessKeyId.isEmpty && !secretAccessKey.isEmpty
    }

    /// 期限の表示・「今日」の判定に使うタイムゾーン。
    var timeZoneObject: TimeZone {
        TimeZone(identifier: timeZone) ?? .current
    }
}

/// Keychainへの保存。`WhenUnlockedThisDeviceOnly` でiCloud同期しない。
enum KeychainStore {
    private static let service = "app.keytodo.connection"
    private static let account = "default"

    /// 未保存ならnil。読み取り自体の失敗(ロック中等)はthrowする。
    /// 失敗を未設定とみなすと、保存済みでも初期設定画面を出してしまうため。
    static func load() throws -> StorageSettings? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw KeychainError(status: status) }
        guard let data = item as? Data else { return nil }
        do {
            return try JSONDecoder().decode(StorageSettings.self, from: data)
        } catch {
            throw KeychainError(status: errSecDecode)
        }
    }

    static func save(_ settings: StorageSettings) throws {
        let data = try JSONEncoder().encode(settings)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        let attributes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        ]
        let status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound {
            var add = query
            add.merge(attributes) { _, new in new }
            let addStatus = SecItemAdd(add as CFDictionary, nil)
            guard addStatus == errSecSuccess else {
                throw KeychainError(status: addStatus)
            }
        } else if status != errSecSuccess {
            throw KeychainError(status: status)
        }
    }

    static func delete() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)
    }

    struct KeychainError: Error {
        let status: OSStatus
    }
}
