/*
 * Input of bindgen/generate.ps1, not part of the crate: what `sys::cuvid`
 * is generated from.
 */
/* nvcuvid.h names wchar_t, which C only has through this header. */
#include <stddef.h>

#include "cuda_shim.h"

#include "cuviddec.h"
#include "nvcuvid.h"

/*
 * The library is loaded at run time, so the crate needs the type of each
 * entry point, not a declaration to link against. `--ignore-functions` drops
 * the declarations; these typedefs keep their signatures.
 */
#define NVCODEC_FN(name) typedef __typeof__(&name) PFN_##name

NVCODEC_FN(cuvidGetDecoderCaps);
NVCODEC_FN(cuvidCreateDecoder);
NVCODEC_FN(cuvidDestroyDecoder);
NVCODEC_FN(cuvidDecodePicture);
NVCODEC_FN(cuvidGetDecodeStatus);
NVCODEC_FN(cuvidReconfigureDecoder);
NVCODEC_FN(cuvidMapVideoFrame64);
NVCODEC_FN(cuvidUnmapVideoFrame64);
NVCODEC_FN(cuvidCreateVideoParser);
NVCODEC_FN(cuvidParseVideoData);
NVCODEC_FN(cuvidDestroyVideoParser);

/*
 * The two entry points of the opaque-output path. The header in the tree
 * carries their structure (CUVIDREGISTERDECODESURFACESINFO) but not their
 * declarations; the signatures are the ones `encdec/src/nvidia/nvidia_loader.h`
 * uses.
 */
typedef CUresult(CUDAAPI *PFN_cuvidRegisterDecodeSurfaces)(
    CUvideodecoder, CUVIDREGISTERDECODESURFACESINFO *);
typedef CUresult(CUDAAPI *PFN_cuvidDecodePictureAsync)(
    CUvideodecoder, CUVIDPICPARAMS *, CUstream);
