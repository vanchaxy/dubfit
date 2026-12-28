/* SoX Resampler Library      Copyright (c) 2007-16 robs@users.sourceforge.net
 * Licence for this file: LGPL v2.1                  See LICENCE for details. */

/* Dub Fitter build configuration (2026-11-25), in place of the file that
 * upstream's CMake generates: plain-C engines only (no SIMD, no
 * avfft/pffft), with the 64-bit (double) constant-rate engine enabled so
 * VHQ (28-bit) resampling runs in double precision, and the high-precision
 * clock for irrational ratios. */

#if !defined soxr_config_included
#define soxr_config_included

#define AVCODEC_FOUND 0
#define AVUTIL_FOUND 0
#define WITH_PFFFT 0

#define HAVE_FENV_H 1
#define HAVE_STDBOOL_H 1
#define HAVE_STDINT_H 1
#define HAVE_LRINT 0
#define HAVE_BIGENDIAN 0

#define WITH_CR32 1
#define WITH_CR32S 0
#define WITH_CR64 1
#define WITH_CR64S 0
#define WITH_VR32 1

#define WITH_HI_PREC_CLOCK 1
#define WITH_FLOAT_STD_PREC_CLOCK 0
#define WITH_DEV_TRACE 0

#endif
