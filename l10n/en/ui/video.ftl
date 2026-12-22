### How a stream is encoded.

# What encodes the video of a share.
# $encoder (String) - its name: "NVENC"
# $card (String) - the graphics card it runs on: "GeForce RTX 5090"
encoder-hardware-on = { $encoder } ({ $card }), hardware

# $encoder (String) - the name of the encoder: "NVENC"
# $card (String) - the graphics card it runs on: "GeForce RTX 5090"
encoder-software-on = { $encoder } ({ $card }), software

# $encoder (String) - its name: "NVENC"
encoder-hardware = { $encoder }, hardware

# $encoder (String) - the name of the encoder: "NVENC"
encoder-software = { $encoder }, software

# $codec (String) - a video format: "AV1"
# $encoder (String) - one of the four messages above
encoder-of-codec = { $codec } with { $encoder }
