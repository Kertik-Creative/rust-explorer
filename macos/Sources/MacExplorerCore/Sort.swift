import Foundation

public enum NaturalSort {
    public static func compare(_ a: String, _ b: String) -> ComparisonResult {
        let ba = Array(a.utf8)
        let bb = Array(b.utf8)
        var ia = 0
        var ib = 0

        while ia < ba.count && ib < bb.count {
            if ba[ia] >= 0x80 || bb[ib] >= 0x80 {
                let remA = String(decoding: ba[ia...], as: UTF8.self)
                let remB = String(decoding: bb[ib...], as: UTF8.self)
                return compareUnicode(remA, remB)
            }
            if isDigit(ba[ia]) && isDigit(bb[ib]) {
                var ea = ia
                while ea < ba.count && isDigit(ba[ea]) { ea += 1 }
                var eb = ib
                while eb < bb.count && isDigit(bb[eb]) { eb += 1 }
                let ord = compareDigitRuns(ba[ia..<ea], bb[ib..<eb])
                if ord != .orderedSame { return ord }
                ia = ea
                ib = eb
            } else {
                let ca = asciiLower(ba[ia])
                let cb = asciiLower(bb[ib])
                if ca < cb { return .orderedAscending }
                if ca > cb { return .orderedDescending }
                ia += 1
                ib += 1
            }
        }
        if ba.count - ia < bb.count - ib { return .orderedAscending }
        if ba.count - ia > bb.count - ib { return .orderedDescending }
        return .orderedSame
    }

    private static func compareUnicode(_ a: String, _ b: String) -> ComparisonResult {
        let charsA = Array(a)
        let charsB = Array(b)
        var ia = 0
        var ib = 0
        while ia < charsA.count && ib < charsB.count {
            if let da = charsA[ia].asciiValue, isDigit(da), let db = charsB[ib].asciiValue, isDigit(db) {
                var runA: [UInt8] = []
                while ia < charsA.count, let v = charsA[ia].asciiValue, isDigit(v) {
                    runA.append(v)
                    ia += 1
                }
                var runB: [UInt8] = []
                while ib < charsB.count, let v = charsB[ib].asciiValue, isDigit(v) {
                    runB.append(v)
                    ib += 1
                }
                let ord = compareDigitRuns(runA[...], runB[...])
                if ord != .orderedSame { return ord }
            } else {
                let la = String(charsA[ia]).lowercased()
                let lb = String(charsB[ib]).lowercased()
                if la < lb { return .orderedAscending }
                if la > lb { return .orderedDescending }
                ia += 1
                ib += 1
            }
        }
        if charsA.count - ia < charsB.count - ib { return .orderedAscending }
        if charsA.count - ia > charsB.count - ib { return .orderedDescending }
        return .orderedSame
    }

    private static func compareDigitRuns(_ runA: ArraySlice<UInt8>, _ runB: ArraySlice<UInt8>) -> ComparisonResult {
        let trimA = runA.drop(while: { $0 == 0x30 })
        let trimB = runB.drop(while: { $0 == 0x30 })
        if trimA.count != trimB.count {
            return trimA.count < trimB.count ? .orderedAscending : .orderedDescending
        }
        for (x, y) in zip(trimA, trimB) {
            if x != y { return x < y ? .orderedAscending : .orderedDescending }
        }
        // StrCmpLogicalW tie-breaker: longer digit run (more leading zeros) sorts first
        if runA.count != runB.count {
            return runB.count < runA.count ? .orderedAscending : .orderedDescending
        }
        return .orderedSame
    }

    @inline(__always) private static func isDigit(_ b: UInt8) -> Bool { b >= 0x30 && b <= 0x39 }
    @inline(__always) private static func asciiLower(_ b: UInt8) -> UInt8 { (b >= 0x41 && b <= 0x5A) ? (b + 32) : b }

    public static func buildViewIndices(
        snapshot: DirSnapshot,
        showHidden: Bool,
        filter: SearchQuery?,
        sortCol: SortColumn,
        sortOrder: SortOrder,
        foldersFirst: Bool
    ) -> [Int] {
        var indices: [Int] = []
        indices.reserveCapacity(snapshot.count)

        for i in 0..<snapshot.count {
            let e = snapshot.entries[i]
            if !showHidden && e.isHidden { continue }
            if let q = filter, !SearchEngine.matchesEntry(q, name: e.name, ext: e.ext, size: e.size, isDir: e.isDir) {
                continue
            }
            indices.append(i)
        }

        indices.sort { ia, ib in
            let ea = snapshot.entries[ia]
            let eb = snapshot.entries[ib]

            if foldersFirst && ea.isDir != eb.isDir {
                return ea.isDir && !eb.isDir
            }

            var ord: ComparisonResult
            switch sortCol {
            case .name:
                ord = compare(ea.name, eb.name)
            case .dateModified, .dateDeleted:
                if ea.modifiedAt < eb.modifiedAt { ord = .orderedAscending }
                else if ea.modifiedAt > eb.modifiedAt { ord = .orderedDescending }
                else { ord = .orderedSame }
            case .itemType:
                ord = compare(ea.ext, eb.ext)
            case .size:
                if ea.size < eb.size { ord = .orderedAscending }
                else if ea.size > eb.size { ord = .orderedDescending }
                else { ord = .orderedSame }
            case .originalLocation:
                ord = compare(ea.relPath, eb.relPath)
            }

            if sortOrder == .descending {
                if ord == .orderedAscending { ord = .orderedDescending }
                else if ord == .orderedDescending { ord = .orderedAscending }
            }

            if ord != .orderedSame {
                return ord == .orderedAscending
            }
            let tie = compare(ea.name, eb.name)
            if tie != .orderedSame { return tie == .orderedAscending }
            if ea.name != eb.name { return ea.name < eb.name }
            return ia < ib
        }

        return indices
    }

    public static func findTypeaheadIndex(
        snapshot: DirSnapshot,
        indices: [Int],
        query: String,
        startAfter: Int
    ) -> Int? {
        guard !indices.isEmpty, !query.isEmpty else { return nil }
        let qLower = query.lowercased()
        let count = indices.count
        let start = (startAfter + 1 < count && startAfter >= 0) ? (startAfter + 1) : 0
        for offset in 0..<count {
            let pos = (start + offset) % count
            let name = snapshot.entries[indices[pos]].name
            if name.lowercased().hasPrefix(qLower) {
                return pos
            }
        }
        return nil
    }
}
