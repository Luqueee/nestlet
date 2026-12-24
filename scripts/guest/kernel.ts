// The kernel source of both guests. Apart from build.ts because the macOS release publishes it too.
export const kernelVersion = '6.12.63';
export const kernel = {
  url: `https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-${kernelVersion}.tar.xz`,
  sha256: '9502c5ffe4b894383c97abfccf74430a84732f04ee476b9c0d87635b29df7db3', // kernel.org's signed sha256sums
};
