#!/usr/bin/env swift

import Foundation
import Vision
import CoreImage
import AppKit

// Face detection utility using Apple Vision Framework
// Usage: ./face-detector <image-path>
// Output: JSON with normalized face bounding boxes

func detectFaces(imagePath: String) -> [[String: Double]] {
    guard let image = NSImage(contentsOfFile: imagePath),
          let cgImage = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
        return []
    }
    
    // Use face landmarks for more accurate detection
    let request = VNDetectFaceLandmarksRequest()
    let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
    
    do {
        try handler.perform([request])
    } catch {
        return []
    }
    
    guard let observations = request.results else {
        return []
    }
    
    var faces: [[String: Double]] = []
    for observation in observations {
        let box = observation.boundingBox
        
        // Get landmarks for more accurate face center calculation
        var faceCenterX = box.origin.x + box.size.width / 2.0
        var faceCenterY = box.origin.y + box.size.height / 2.0
        
        if let landmarks = observation.landmarks {
            // Use nose tip for more accurate center point
            if let nose = landmarks.nose, let noseTip = nose.normalizedPoints.first {
                faceCenterX = noseTip.x
                faceCenterY = noseTip.y
            }
        }
        
        // Vision uses bottom-left origin, normalized 0-1
        // Convert to a bounding box centered on the accurate face position
        faces.append([
            "x": Double(faceCenterX - box.size.width / 2.0),
            "y": Double(faceCenterY - box.size.height / 2.0),
            "width": Double(box.size.width),
            "height": Double(box.size.height),
            "confidence": Double(observation.confidence)
        ])
    }
    
    return faces
}

// Main execution
guard CommandLine.arguments.count > 1 else {
    let error = ["error": "Usage: face-detector <image-path>"]
    if let jsonData = try? JSONSerialization.data(withJSONObject: error),
       let jsonString = String(data: jsonData, encoding: .utf8) {
        print(jsonString)
    }
    exit(1)
}

let imagePath = CommandLine.arguments[1]
let faces = detectFaces(imagePath: imagePath)

let result = ["faces": faces]
if let jsonData = try? JSONSerialization.data(withJSONObject: result, options: .prettyPrinted),
   let jsonString = String(data: jsonData, encoding: .utf8) {
    print(jsonString)
} else {
    print("{\"faces\": []}")
}
