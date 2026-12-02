
extension LiveOverlayRenderer {
    func addTrackingMarks() {
        for (layer, x, y, color) in [(pointerLayer as CALayer, 14.0, 14.0, NSColor.magenta),
                                     (hudLayer, 5.0, 12.0, .green),
                                     (loupeLayer, 5.0, 12.0, .yellow)] {
            let mark = CALayer()
            mark.frame = CGRect(x: x, y: y, width: 4, height: 4)
            mark.backgroundColor = color.cgColor
            mark.zPosition = 10000
            layer.addSublayer(mark)
        }
    }
}
