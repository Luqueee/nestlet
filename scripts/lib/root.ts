// Every entry point lives in scripts/<dir>/, so the repository root is two levels up.
export const root = import.meta.dir.split('/').slice(0, -2).join('/');
