import Foundation
import Security

/// One API key per vendor, on this device only.
enum Keychain {
    private static func query(_ vendor: String) -> [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: "app.freefall.key", kSecAttrAccount: vendor]
    }

    static func save(_ key: String, vendor: String) -> Bool {
        SecItemDelete(query(vendor) as CFDictionary)
        var item = query(vendor)
        item[kSecValueData] = Data(key.utf8)
        item[kSecAttrAccessible] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        return SecItemAdd(item as CFDictionary, nil) == errSecSuccess
    }

    static func load(vendor: String) -> String? {
        var item = query(vendor)
        item[kSecReturnData] = true
        var found: CFTypeRef?
        guard SecItemCopyMatching(item as CFDictionary, &found) == errSecSuccess, let data = found as? Data else {
            return nil
        }
        return String(decoding: data, as: UTF8.self)
    }
}
