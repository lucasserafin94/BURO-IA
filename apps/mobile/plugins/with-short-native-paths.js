// Windows: React Native's CMake/ninja object paths exceed MAX_PATH (260)
// inside node_modules (e.g. gesture-handler codegen). Shorter object paths
// and a short staging folder keep Android builds working without changing
// the system's long-path setting. No effect on macOS/Linux builds.
const { withAppBuildGradle } = require('expo/config-plugins');

module.exports = function withShortNativePaths(config) {
  if (process.platform !== 'win32') return config;
  return withAppBuildGradle(config, (c) => {
    if (c.modResults.contents.includes('CMAKE_OBJECT_PATH_MAX')) return c;
    c.modResults.contents = c.modResults.contents
      .replace(
        /(\n    defaultConfig \{\n)/,
        `$1        externalNativeBuild { cmake { arguments "-DCMAKE_OBJECT_PATH_MAX=128" } }\n`,
      )
      .replace(
        /(\n    defaultConfig \{)/,
        `\n    externalNativeBuild { cmake { buildStagingDirectory = file("\${System.getenv('SystemDrive') ?: 'C:'}/bx") } }$1`,
      );
    return c;
  });
};
