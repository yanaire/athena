function athena_rc
inputs = readmatrix('rc-input.csv');
r = inputs(1);
c = inputs(2);
selected = inputs(3);
f = selected .* 10 .^ linspace(-2, 2, 41);
f(21) = selected;
response = 1 ./ (1 + 1i .* (2 .* pi .* f .* r .* c));
gain = abs(response);
phase = rad2deg(angle(response));

file = fopen('rc-curve.csv', 'w');
assert(file ~= -1, 'Could not create the curve.');
fprintf(file, 'frequency_hz,gain_v_per_v,phase_degrees\n');
fprintf(file, '%.17g,%.17g,%.17g\n', [f; gain; phase]);
assert(fclose(file) == 0, 'Could not close the curve.');

figureHandle = figure('Visible', 'off', 'Color', 'white', 'Position', [100 100 840 580]);
tiles = tiledlayout(figureHandle, 2, 1, 'TileSpacing', 'compact');
gainAxes = nexttile(tiles);
semilogx(gainAxes, f, 20 .* log10(gain), 'LineWidth', 1.6);
hold(gainAxes, 'on');
semilogx(gainAxes, selected, 20 .* log10(gain(21)), 'o', 'MarkerSize', 6);
ylabel(gainAxes, 'Gain (dB)');
title(gainAxes, 'First-order RC low-pass response');
grid(gainAxes, 'on');
phaseAxes = nexttile(tiles);
semilogx(phaseAxes, f, phase, 'LineWidth', 1.6);
hold(phaseAxes, 'on');
semilogx(phaseAxes, selected, phase(21), 'o', 'MarkerSize', 6);
ylabel(phaseAxes, 'Phase (degrees)');
xlabel(phaseAxes, 'Frequency (Hz)');
grid(phaseAxes, 'on');
exportgraphics(tiles, 'rc-response.png', 'Resolution', 120, 'BackgroundColor', 'white');
close(figureHandle);
fprintf('ATHENA_MATLAB_RELEASE=%s\n', version('-release'));
end
