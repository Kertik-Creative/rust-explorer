import CoreGraphics

struct ExplorerLayout {
    static let tabStripH: CGFloat = 40.0
    static let navBarH: CGFloat = 48.0
    static let commandBarH: CGFloat = 48.0
    static let statusBarH: CGFloat = 26.0
    static let splitterW: CGFloat = 4.0

    let tabStrip: CGRect
    let navBar: CGRect
    let commandBar: CGRect
    let navPane: CGRect
    let navSplitter: CGRect
    let viewport: CGRect
    let detailsSplitter: CGRect
    let detailsPane: CGRect
    let statusBar: CGRect

    static func compute(
        width: CGFloat,
        height: CGFloat,
        navWidth: CGFloat,
        detailsWidth: CGFloat,
        showDetailsPane: Bool
    ) -> ExplorerLayout {
        let w = max(0, width)
        let h = max(0, height)
        let tabStrip = CGRect(x: 0, y: 0, width: w, height: tabStripH)
        let navBar = CGRect(x: 0, y: tabStripH, width: w, height: navBarH)
        let commandBar = CGRect(x: 0, y: navBar.maxY, width: w, height: commandBarH)

        let chromeTop = commandBar.maxY
        let statusY = max(chromeTop, h - statusBarH)
        let statusBar = CGRect(x: 0, y: statusY, width: w, height: statusBarH)
        let bodyH = max(0, statusY - chromeTop)

        let navSplitW = w >= splitterW ? splitterW : 0
        let detSplitW = (showDetailsPane && w >= navSplitW + splitterW) ? splitterW : 0
        let splittersTotal = navSplitW + detSplitW
        let minViewport = min(120.0, max(0, w - splittersTotal) * 0.4)
        let maxSide = max(0, w - splittersTotal - minViewport)

        var nw = max(0, navWidth)
        var dw = showDetailsPane ? max(0, detailsWidth) : 0
        let sum = nw + dw
        if sum > maxSide && sum > 0 {
            let s = maxSide / sum
            nw *= s
            dw *= s
        }

        let navPane = CGRect(x: 0, y: chromeTop, width: nw, height: bodyH)
        let navSplitter = CGRect(x: navPane.maxX, y: chromeTop, width: navSplitW, height: bodyH)
        let detX = max(navSplitter.maxX + detSplitW, w - dw)
        let detSplitX = max(navSplitter.maxX, detX - detSplitW)
        let viewportW = max(0, detSplitX - navSplitter.maxX)
        let viewport = CGRect(x: navSplitter.maxX, y: chromeTop, width: viewportW, height: bodyH)
        let detailsSplitter = CGRect(x: detSplitX, y: chromeTop, width: detSplitW, height: bodyH)
        let detailsPane = CGRect(x: detailsSplitter.maxX, y: chromeTop, width: max(0, w - detailsSplitter.maxX), height: bodyH)

        return ExplorerLayout(
            tabStrip: tabStrip,
            navBar: navBar,
            commandBar: commandBar,
            navPane: navPane,
            navSplitter: navSplitter,
            viewport: viewport,
            detailsSplitter: detailsSplitter,
            detailsPane: detailsPane,
            statusBar: statusBar
        )
    }
}
