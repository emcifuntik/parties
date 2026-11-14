/*
 * Input of bindgen/generate.ps1, not part of the crate.
 *
 * The cuvid headers include <cuda.h> for a handful of handle types. This
 * file stands in for it, so that generating the bindings needs no CUDA
 * Toolkit. Every type declared here is blocked from the generated output:
 * the Rust side takes them from `sys::cuda`, which is written by hand.
 */
#ifndef PARTIES_NVCODEC_CUDA_SHIM_H
#define PARTIES_NVCODEC_CUDA_SHIM_H

/* Keeps cuviddec.h from including <cuda.h>. */
#define __cuda_cuda_h__
/* Any value of at least 3020 selects the 64-bit device pointers. */
#define CUDA_VERSION 12090

#ifdef _WIN32
#define CUDAAPI __stdcall
#else
#define CUDAAPI
#endif

typedef int CUresult;
typedef void *CUcontext;
typedef void *CUstream;
typedef void *CUarray;
typedef unsigned long long CUdeviceptr;

#endif
