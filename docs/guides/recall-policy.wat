;; Feature bit 2 indicates a structured reply reference. Return a retrieval proposal.
(module
  (func (export "aionema_retrieve_v1") (param $features i32) (result i32)
    local.get $features
    i32.const 4
    i32.and
    i32.const 0
    i32.ne))
