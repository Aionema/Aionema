"""Require CPU graph parity on every locally generated nonempty case before export."""

import numpy as np
import onnxruntime as ort


def verify(fresh_graph, golden, calibration):
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = 1
    session = ort.InferenceSession(fresh_graph, opts, providers=["CPUExecutionProvider"])
    types = {"tensor(float)": np.float32, "tensor(int64)": np.int64, "tensor(bool)": np.bool_}
    temperatures = np.asarray([calibration["temperatures"][k] for k in "rump"])
    for case in golden["cases"]:
        if case["K"] == 0:
            continue
        a = case["input"]
        feed = {t.name: np.array([a[t.name]], dtype=types[t.type]) for t in session.get_inputs()}
        order, selected, logits, probs, scores, stop, delta, legal, decision = session.run(None, feed)
        indices = [s["choice"] for s in case["steps"] if s["choice"] >= 0]
        np.testing.assert_array_equal(order[0], indices + [-1] * (16 - len(indices)))
        np.testing.assert_array_equal(selected[0], case["selected"])
        numeric = {"rtol": 1e-4, "atol": 1e-5, "equal_nan": False}
        np.testing.assert_allclose(logits[0], case["logits"], **numeric)
        p = 1 / (1 + np.exp(-np.asarray(case["logits"]) / temperatures))
        np.testing.assert_allclose(probs[0], p * np.array(a["valid"])[:, None], **numeric)
        for actual, key in [
            (scores, "scores"),
            (stop, "stop"),
            (delta, "delta"),
            (legal, "legal"),
            (decision, "decision_mask"),
        ]:
            expected = [s[key] for s in case["steps"]]
            if actual.dtype == np.bool_:
                np.testing.assert_array_equal(actual[:, 0], expected)
            else:
                np.testing.assert_allclose(actual[:, 0], expected, **numeric)

    def describe(io):
        return [{"name": t.name, "shape": t.shape, "dtype": t.type[7:-1]} for t in io]

    return describe(session.get_inputs()), describe(session.get_outputs())
