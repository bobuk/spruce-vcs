variable "region" {
  default = "eu"
}

resource "shop_cart" "main" {
  size = 1
  name = "cart"
}

variable "two" {}

# the last one
output "keep" {
  value = 9
}
