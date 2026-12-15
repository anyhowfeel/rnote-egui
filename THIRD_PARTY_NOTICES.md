# Third-party model notices

Recognition models are downloaded only after the user enables the corresponding feature or asks for the model. The model weights are separate from Rnote's GPL-3.0-or-later application licence.

## Handwriting to text

The optional text model is PP-OCRv6 small, fine-tuned for handwritten lines by the Rnote model project. The project releases the weights under Apache-2.0 and credits Atsunobu Kotani, Stefanie Tellex and James Tompkin for the BRUSH handwriting data and permission to publish the trained weights. The BRUSH dataset itself is not redistributed and retains its own terms.

The paper describing BRUSH is:

> Atsunobu Kotani, Stefanie Tellex and James Tompkin. “Generating Handwriting via Decoupled Style Descriptors.” *European Conference on Computer Vision*, 2020, pp. 764–780.

- [Rnote handwriting model, weights, credits and licence](https://github.com/anyhowfeel/rnote-handwriting-model)
- [BRUSH paper](https://arxiv.org/abs/2008.11354)
- [PaddleOCR source and licence](https://github.com/PaddlePaddle/PaddleOCR)

## Handwriting to LaTeX

The optional formula model is InkTeX v2 by Wosca, released under the MIT licence. Rnote downloads the author's five-graph FP16 ONNX bundle.

- [InkTeX source and licence](https://github.com/Wosca/inktex)
- [InkTeX v2 model release](https://github.com/Wosca/inktex/releases/tag/v0.2.0-models)

## Runtime support

Rnote downloads model files and passes their directory and the selected device to a recognizer executable configured by the user. The executable must implement Rnote's line-based JSON protocol. Rnote does not currently ship that executable or its inference runtime. Device discovery and fallback therefore depend on the configured recognizer. The released InkTeX ONNX bundle is described by its author as an iPad bundle, so this fork has not established that it runs on Windows CPU, GPU or NPU through a general-purpose runtime.

This is a release limitation. Do not describe the current model downloads as a ready-to-use, hardware-accelerated recognition feature.
