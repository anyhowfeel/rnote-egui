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

The optional formula model is InkTeX v4 by Wosca. Rnote downloads the author's INT8 ONNX bundle unchanged. Its weights are for non-commercial use only, under [CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/). The preparation of the strokes in `crates/rnote-egui/src/inktex` is ported from the InkTeX source, which is under the MIT licence, Copyright (c) 2026 Oscar Laredo.

- [InkTeX source and licence](https://github.com/Wosca/inktex)
- [InkTeX v4 model release](https://github.com/Wosca/inktex/releases/tag/v0.7.0-inktex-v4)

## Runtime support

Rnote runs both models on the CPU with [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT licence, Copyright (c) Microsoft Corporation), which is linked into the application.

A recognizer executable configured by the user can be used instead, for text and for formulas. Rnote passes it the directory of the models and the selected device. The executable must implement Rnote's line-based JSON protocol. Device discovery and fallback depend on it.

Do not describe text recognition as ready to use, nor any recognition as hardware-accelerated.
