'use strict';

// Synthetic metadata for exercising saved tool results without running a host.
const common = { registryVersion: 1, protocol: '2025-06-18', version: '1.0.0' };

module.exports = {
  measurements: { ...common, server: 'athena-measurements', displayName: 'Measurement statistics',
    tool: 'calculate_csv', alias: 'calculate_csv', resultKind: 'csv-statistics' },
  circuits: { ...common, server: 'athena-circuits', displayName: 'RC step response',
    tool: 'calculate_rc_response', alias: 'calculate_rc_response', resultKind: 'rc-step-response' }
};
